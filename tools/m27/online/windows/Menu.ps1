# Only Install.ps1 loads the native firmware adapter. Tests supply a private dictionary.
function Read-AnathemaVariable($Name) { [Anathema.Firmware]::Read($Name) }
function Write-AnathemaVariable($Name, $Value) { [Anathema.Firmware]::Write($Name,$Value) }
function Read-AnathemaBootNames { [Anathema.Firmware]::BootNames() }

function Get-AnathemaOrder([string]$Hex) {
    $bytes = [Convert]::FromHexString($Hex)
    if ($bytes.Length -lt 6 -or $bytes.Length % 2) { throw 'Cannot read UEFI boot order.' }
    for ($i=4; $i -lt $bytes.Length; $i+=2) { '{0:X4}' -f [BitConverter]::ToUInt16($bytes,$i) }
}

function Read-StartSettings($Path) {
    Assert-AnathemaBootFile $Path 2048
    $cfg = [Text.Encoding]::Latin1.GetString([IO.File]::ReadAllBytes($Path))
    if ($cfg -cnotmatch '\Adefault=(other|macos)\nname=[ -~]{1,80}\npart=([a-f0-9]{32})\npath=(\\[ -~]+)\n\z') {
        throw 'Invalid previous start.cfg'
    }
    return @{First=$Matches[1]; Part=$Matches[2]; Path=$Matches[3]}
}

function Assert-MenuProgram($Path) {
    Assert-AnathemaBootFile $Path 4MB
    $text = [Text.Encoding]::Latin1.GetString([IO.File]::ReadAllBytes($Path))
    if (!$text.StartsWith('MZ') -or !$text.Contains('anathema-start-menu 1') -or $text.Contains('anathema-xboot: ')) {
        throw 'Invalid Anathema start menu'
    }
}

function Get-AnathemaMenu($Plan, [string]$First, [switch]$Prompt) {
    $guid = [Convert]::ToHexString(([guid]$Plan.EspId).ToByteArray()).ToLowerInvariant()
    $esp = $Plan.EspPart
    $extent = '{0}:{1}:{2}' -f $esp.PartitionNumber,($esp.Offset / 512),($esp.Size / 512)
    $previous = '-'
    $default = 'other'
    $cfg = [IO.Path]::Combine($Plan.Esp,'anathema\start.cfg')
    if ([IO.File]::Exists($cfg)) {
        $old = Read-StartSettings $cfg
        if ($old.Part -cne $guid) { throw 'Previous menu names another ESP' }
        $previous = $old.Path
        $default = $old.First
    }
    $before = @{BootOrder=(Read-AnathemaVariable BootOrder); BootNext=(Read-AnathemaVariable BootNext)}
    $order = @(Get-AnathemaOrder $before.BootOrder)
    $numbers = $order.Clone()
    if ($before.BootNext) { $numbers += @(Get-AnathemaOrder $before.BootNext) }
    foreach ($id in $numbers) { $before["Boot$id"] = Read-AnathemaVariable "Boot$id" }
    # An Anathema entry outside BootOrder can sit above a free number. The planner has to see it to reuse it.
    foreach ($slot in Read-AnathemaBootNames) { $before[$slot] = Read-AnathemaVariable $slot }
    # Never replace an unlisted option.
    for ($free=0; $free -le 65535; $free++) {
        $slot = 'Boot{0:X4}' -f $free
        if ($before.ContainsKey($slot)) { continue }
        $before[$slot] = Read-AnathemaVariable $slot
        if (!$before[$slot]) { break }
    }
    $snapshot = @(foreach ($k in $before.Keys) { if ($before[$k]) { "$k $($before[$k])" } })
    $exe = "$PSScriptRoot\..\boot-plan.exe"
    if (![IO.File]::Exists($exe)) { throw 'Build boot-plan.exe first (docs/partition-install.md).' }
    if (!$First) { $First = $default }
    do {
        $lines = @($snapshot | & $exe $guid $First $free $previous $extent)
        if ($LASTEXITCODE -or $lines.Count -ne 10) { throw 'Could not plan a safe start menu.' }
        if (!$Prompt) { break }
        $lines[3..5] | ForEach-Object { Write-Host $_ }
        $number = if ($default -eq 'other') { 1 } else { 2 }
        $answer = Read-Host "Choose 1 or 2 [$number]"
        if (!$answer) { break }
        $First = switch ($answer) { '1' {'other'} '2' {'macos'} default {throw 'Choose 1 or 2.'} }
        $Prompt = $false
    } while ($true)
    $after = $before.Clone()
    $key = $lines[0]
    if ($key -cnotmatch '^Boot[0-9A-F]{4}$' -or !$before.ContainsKey($key)) { throw 'Unexpected boot number' }
    $after[$key] = $lines[1]
    $after.BootOrder = $lines[2]
    $loader = [IO.Path]::Combine($Plan.Esp,$lines[9].Substring(6))
    Assert-AnathemaBootFile $loader
    $other = [IO.File]::ReadAllBytes($loader)
    $program = [Text.Encoding]::Latin1.GetString($other)
    if (!$program.StartsWith('MZ') -or $program.Contains('anathema-xboot: ') -or $program.Contains('anathema-start-menu')) {
        throw 'The other boot entry must name an independent EFI program.'
    }
    $fallback = [IO.Path]::Combine($Plan.Esp,'EFI\BOOT\BOOTX64.EFI')
    if ([IO.File]::Exists($fallback) -and [Text.Encoding]::Latin1.GetString([IO.File]::ReadAllBytes($fallback)).Contains('anathema-xboot: ')) {
        throw 'Another xboot at the fallback path would override this installation.'
    }
    $saved = [IO.Path]::Combine($Plan.Esp,'anathema\boot-order-before.txt')
    $original = if ([IO.File]::Exists($saved)) { [IO.File]::ReadAllText($saved) } else { $order -join ' ' }
    return @{Before=$before; After=$after; Key=$key; Loader=$loader; First=$First; Original=$original
             OtherHash=[Convert]::ToHexString([Security.Cryptography.SHA256]::HashData($other))
             Settings=($lines[6..9] -join "`n") + "`n"; Changed=[Collections.Generic.Stack[string]]::new()}
}

function Add-AnathemaMenu($Menu, $Files, $Receipt) {
    $extra = @{'anathema\start.cfg'=$Menu.Settings; 'anathema\boot-order-before.txt'=$Menu.Original}
    foreach ($key in $extra.Keys) {
        $Files[$key] = [Text.Encoding]::ASCII.GetBytes($extra[$key])
        $Receipt.boot[$key.Replace('\','/')] = [Convert]::ToHexString([Security.Cryptography.SHA256]::HashData($Files[$key]))
    }
}

function Assert-BootVariables($Expected) {
    foreach ($key in $Expected.Keys) {
        if ((Read-AnathemaVariable $key) -ne $Expected[$key]) { throw "UEFI $key changed or write refused" }
    }
}

function Set-AnathemaMenu($Menu) {
    Assert-BootVariables $Menu.Before
    if ((Get-BootFileHash $Menu.Loader) -ne $Menu.OtherHash) { throw 'Other loader changed' }
    foreach ($key in $Menu.Key,'BootOrder') {
        if ($Menu.Before[$key] -eq $Menu.After[$key]) { continue }
        if ((Read-AnathemaVariable $key) -ne $Menu.Before[$key]) { throw "UEFI $key changed" }
        $Menu.Changed.Push($key)
        Write-AnathemaVariable $key $Menu.After[$key]
        if ((Read-AnathemaVariable $key) -ne $Menu.After[$key]) { throw "Firmware refused $key" }
    }
    Assert-BootVariables $Menu.After
}

function Undo-AnathemaMenu($Menu) {
    while ($Menu.Changed.Count) {
        $key = $Menu.Changed.Pop()
        $now = Read-AnathemaVariable $key
        if ($now -eq $Menu.After[$key] -or ($key -eq 'BootOrder' -and $now -ne $Menu.Before[$key])) {
            Write-AnathemaVariable $key $Menu.Before[$key]
        }
    }
    Assert-BootVariables $Menu.Before
}

# PowerShell skips catch on Ctrl+C but still runs finally, so the undo has to live there.
function Invoke-AnathemaInstall($Menu, $State, [scriptblock]$Write) {
    try { & $Write } finally {
        if (!$State.Published) {
            # A failed undo must not hide why the installation stopped, or the way out.
            try { if ($Menu.Changed.Count) { Undo-AnathemaMenu $Menu } }
            catch { Write-Warning "Could not restore the UEFI boot entries: $($_.Exception.Message)" }
            Write-Warning 'The partition or EFI files may be incomplete. Look for the reason first, then see "After a cut" in docs/partition-install.md.'
        }
    }
}
