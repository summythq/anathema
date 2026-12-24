#requires -Version 7.3
param([Parameter(Mandatory)][string]$Fixture)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
. "$PSScriptRoot\Plan.ps1"
. "$PSScriptRoot\Test-Menu.ps1"
# Firmware.cs is compiled for its list parser alone. Its native calls are never made here.
Add-Type -Path "$PSScriptRoot\Firmware.cs","$PSScriptRoot\Partition.cs","$PSScriptRoot\Previous.cs","$PSScriptRoot\Gpt.cs","$PSScriptRoot\Ntfs.cs"

# The private directory is not a volume. Only Test-Vhd calls the real flush.
$script:flushes = 0
function Sync-AnathemaEsp([string]$Esp) { $script:flushes++ }

function Expect-Refusal([scriptblock]$Action, [string]$Reason) {
    try { & $Action } catch {
        if ($_.Exception.Message -notlike "*$Reason*") { throw }
        return
    }
    throw "Expected refusal matching $Reason"
}

$plain = [IO.File]::ReadAllBytes((Join-Path $Fixture 'plain.gpt'))
$diskGuid = [guid]::new([byte[]]$plain[568..583])
$partGuid = [guid]::new([byte[]]$plain[1040..1055])
function Test-Table([byte[]]$Data) {
    $image = [IO.MemoryStream]::new($Data)
    try {
        [Anathema.Partition]::ImageProof($image,$diskGuid,$partGuid,'7c3457ef-0000-11aa-aa11-00306543ecac',20480,20480)
    } finally { $image.Dispose() }
}
if (!(Test-Table $plain)) { throw 'No GPT proof' }
Expect-Refusal { Test-Table ([IO.File]::ReadAllBytes((Join-Path $Fixture 'required.gpt'))) } 'required by the platform'
Expect-Refusal { Test-Table ([IO.File]::ReadAllBytes((Join-Path $Fixture 'split.gpt'))) } 'copies disagree'
foreach ($byte in 466, 528, 1056, 48800, 65040) {
    $changed = $plain.Clone()
    $changed[$byte] = $changed[$byte] -bxor 1
    Expect-Refusal { Test-Table $changed } $(if ($byte -eq 466) { 'hybrid' } else { 'Damaged' })
}

# A short final chunk must not include leftover data from the previous read.
$bytes = [byte[]]::new(4MB + 31)
$bytes[4MB] = 17
$stream = [IO.MemoryStream]::new($bytes)
try {
    if ([Anathema.Partition]::FileHash($stream) -cne [Convert]::ToHexString([Security.Cryptography.SHA256]::HashData($bytes))) {
        throw 'Chunked SHA-256 mismatch'
    }
} finally { $stream.Dispose() }

$disk = @{PartitionStyle='GPT'; BusType='NVMe'; IsOffline=$false; IsReadOnly=$false
          LogicalSectorSize=512; UniqueId='test'; Number=2; Guid=[guid]::NewGuid(); SerialNumber='Serial1'; Size=128GB}
$other = @{Number=3; Guid=[guid]::NewGuid(); SerialNumber='Serial2'}
Assert-UniqueDisk $disk @($disk,$other)
$offline = @{Number=4; Guid=$null; SerialNumber='Serial3'; OfflineReason=4; Size=$disk.Size}
Expect-Refusal { Assert-UniqueDisk $disk @($disk,$offline) } 'ID collision'
$other.Guid = $disk.Guid
Expect-Refusal { Assert-UniqueDisk $disk @($disk,$other) } 'Disconnect the clone'
$other.Guid = [guid]::NewGuid()
$other.SerialNumber = ' serial1 '
Expect-Refusal { Assert-UniqueDisk $disk @($disk,$other) } 'not unique'
$other.SerialNumber = ' '
Expect-Refusal { Assert-UniqueDisk $other @($disk,$other) } 'serial number and GPT'
$p = @{DiskNumber=2; IsBoot=$false; IsSystem=$false; IsReadOnly=$false; IsOffline=$false; IsHidden=$false
       DriveLetter='T'; Guid=[guid]::NewGuid(); GptType='{ebd0a0a2-b9e5-4433-87c0-68b6b72699c7}'; Size=40GB; Offset=1MB}
$v = @{DriveType='Fixed'; DriveLetter='T'; FileSystem='NTFS'; FileSystemLabel='ANATHEMA';
       HealthStatus='Healthy'; Path='\\?\Volume{e45412f5-8616-46bc-923f-26cedde0927b}\'}
Assert-AnathemaTarget $disk $p $v FullyDecrypted @()
$apfs = $p.Clone()
$apfs.GptType = '{7c3457ef-0000-11aa-aa11-00306543ecac}'
$apfs.DriveLetter = [char]0
$apfs.AccessPaths = @()
$apfs.PartitionNumber = 3
$apfs.Size = 75000000512
Assert-AnathemaReinstall $disk $apfs
Expect-Refusal { Assert-AnathemaTarget $disk $apfs $v FullyDecrypted @() } 'basic data'
foreach ($flag in 'IsBoot','IsSystem','IsReadOnly','IsHidden','IsOffline') {
    $bad = $apfs.Clone()
    $bad[$flag] = $true
    Expect-Refusal { Assert-AnathemaReinstall $disk $bad } 'dedicated'
}
foreach ($badField in @{DriveLetter='T'},@{AccessPaths=@('C:\data')},@{PartitionNumber=0},@{GptType=$p.GptType}) {
    $bad = $apfs.Clone()
    foreach ($key in $badField.Keys) { $bad[$key] = $badField[$key] }
    Expect-Refusal { Assert-AnathemaReinstall $disk $bad } 'unmounted APFS'
}
Expect-Refusal { Get-AnathemaPlan -Reinstall -PartitionNumber 3 } 'by disk'
Expect-Refusal { Get-AnathemaPlan -Reinstall -DiskNumber 0 -PartitionNumber 0 } 'by disk'
if ([guid]$v.Path.Substring(10,38) -ne [guid]'e45412f5-8616-46bc-923f-26cedde0927b') { throw 'Volume GUID parsing' }
foreach ($flag in 'IsBoot','IsSystem','IsReadOnly','IsHidden','IsOffline') {
    $bad = $p.Clone()
    $bad[$flag] = $true
    Expect-Refusal { Assert-AnathemaTarget $disk $bad $v FullyDecrypted @() } 'dedicated'
}
foreach ($size in 75000000512, (40GB + 4096), 512GB) {
    $exact = $p.Clone()
    $exact.Size = $size
    Assert-AnathemaTarget $disk $exact $v FullyDecrypted @()
}
foreach ($size in (40GB - 4096), (512GB + 4096), (40GB + 512)) {
    $bad = $p.Clone()
    $bad.Size = $size
    Expect-Refusal { Assert-AnathemaTarget $disk $bad $v FullyDecrypted @() } 'dedicated'
}
Expect-Refusal { & "$PSScriptRoot\Build.ps1" -Image unused -Sha256 ('a' * 64) -SizeMiB 40960 -SizeBytes 75000000512 } 'only one'
Expect-Refusal { & "$PSScriptRoot\Build.ps1" -Image unused -Sha256 ('a' * 64) -SizeBytes 75000000000 } '4096-byte'
# Record the delegated CLI arguments without contacting the catalog or accepting terms.
& {
    function wsl.exe {
        $script:LASTEXITCODE = 0
        if ($args -contains 'wslpath') { return '/tmp/fixture' }
        return ($args -join ' ')
    }
    $exact = & "$PSScriptRoot\Build.ps1" -Image $PSCommandPath -Sha256 ('a' * 64) -SizeBytes 75000000512
    $legacy = & "$PSScriptRoot\Build.ps1" -Image $PSCommandPath -Sha256 ('a' * 64) -SizeMiB 40960
    if ($exact -notlike '*--size-bytes 75000000512' -or $legacy -notlike '*--size-bytes 42949672960') {
        throw 'Partition size changed in the WSL wrapper'
    }
}
$bad = $disk.Clone()
$bad.BusType = 'USB'
Expect-Refusal { Assert-AnathemaTarget $bad $p $v FullyDecrypted @() } 'internal GPT'
Expect-Refusal { Assert-AnathemaTarget $disk $p $v FullyEncrypted @() } 'decrypted'
Expect-Refusal { Assert-AnathemaTarget $disk $p $v FullyDecrypted @(@{Name='important.txt'}) } 'contains files'
$extent = [byte[]]::new(32)
[BitConverter]::GetBytes([uint32]1).CopyTo($extent,0)
[BitConverter]::GetBytes([uint32]2).CopyTo($extent,8)
[BitConverter]::GetBytes([long]1MB).CopyTo($extent,16)
[BitConverter]::GetBytes([long]32GB).CopyTo($extent,24)
[Anathema.Partition]::CheckExtent($extent,2,1MB,32GB)
foreach ($index in 0,8,16,24) {
    $wrong = $extent.Clone()
    $wrong[$index]++
    Expect-Refusal { [Anathema.Partition]::CheckExtent($wrong,2,1MB,32GB) } 'no longer matches'
}

$dir = [IO.Directory]::CreateTempSubdirectory('ana-plan-')
try {
    $stage = $dir.FullName
    $Fixture = (Get-Item -LiteralPath $Fixture).FullName
    $image = "$Fixture\apfs.img"
    $length = 640MB + 147 * 4096
    $receipt = Get-AnathemaReceipt $Fixture $length
    Expect-Refusal { Get-AnathemaReceipt $Fixture 641MB } 'receipt'
    $uuid = $receipt.volume_uuid
    $hash = $receipt.sha256
    $prefix = [IO.File]::ReadAllBytes("$Fixture\extra-volume.prefix")
    $good = [byte[]]::new(4096)
    $reader = [IO.File]::OpenRead($image)
    try { $reader.ReadExactly($good, 0, $good.Length) } finally { $reader.Dispose() }
    $badImage = [IO.File]::Open("$stage\inconsistent.img", [IO.FileMode]::CreateNew)
    try {
        $badImage.SetLength($length)
        $badImage.Write($good,0,4096)
        Expect-Refusal { [Anathema.Partition]::InspectPrevious($badImage,$length) } 'Missing or misplaced APFS checkpoint'
        $badImage.Position = 8192
        $badImage.Write($good,0,4096)
        Expect-Refusal { [Anathema.Partition]::InspectPrevious($badImage,$length) } 'checkpoint map'
        $badImage.Position = 0
        $badImage.Write($prefix,0,$prefix.Length)
        Expect-Refusal { [Anathema.Partition]::CheckImage($badImage,$length,$uuid,$hash) } 'extra APFS volume'
    } finally { $badImage.Dispose() }
    foreach ($name in 'apfs.img','single.img','used.img') {
        $old = [IO.File]::OpenRead("$Fixture\$name")
        try {
            $expected = [IO.File]::ReadAllText("$Fixture\$name.identity")
            if ([Anathema.Partition]::InspectPrevious($old,$old.Length) -cne $expected) {
                throw "Windows and Linux disagree about $name"
            }
            Expect-Refusal { [Anathema.Partition]::InspectPrevious($old,($old.Length - 4096)) } 'length'
        } finally { $old.Dispose() }
    }
    $src = [IO.File]::OpenRead($image)
    try {
        [Anathema.Partition]::CheckImage($src,$length,$uuid,$hash)
        Expect-Refusal { [Anathema.Partition]::CheckImage($src,$length,[guid]::NewGuid(),$hash) } 'boot UUID'
        Expect-Refusal { [Anathema.Partition]::CheckImage($src,641MB,$uuid,$hash) } 'fit partition'
        Expect-Refusal { [Anathema.Partition]::CheckImage($src,$length,$uuid,('0'*64)) } 'changed'
    } finally { $src.Dispose() }
    $src = [IO.File]::OpenRead("$Fixture\single.img")
    try {
        Expect-Refusal { [Anathema.Partition]::CheckImage($src,128MB,$uuid,$hash) } 'Preboot'
    } finally { $src.Dispose() }

    $efi = "$stage\windows-esp"
    foreach ($subdir in 'windows-esp\EFI\Microsoft\Boot','windows-esp\EFI\BOOT') {
        [void][IO.Directory]::CreateDirectory("$stage\$subdir")
    }
    [IO.File]::WriteAllText("$efi\EFI\Microsoft\Boot\bootmgfw.efi", 'MZwindows')
    [IO.File]::WriteAllText("$efi\EFI\BOOT\BOOTX64.EFI", 'fallback')
    Copy-Item -LiteralPath "$Fixture\esp" -Destination $stage -Recurse -Force
    $receipt.volume_uuid = [guid]::NewGuid().ToString()
    Expect-Refusal { Get-AnathemaFiles $stage $receipt } 'UUID mismatch'
    $receipt.volume_uuid = $uuid
    if (Test-AnathemaBootArguments "rd=uuid boot-uuid=$uuid rd=disk0s1" $uuid) {
        throw 'Conflicting root arguments accepted'
    }
    $files = Get-AnathemaFiles $stage $receipt
    $plan = @{Esp=$efi; Free=100MB; Previous=$null; PreviousArgs=$null; BootProof=$null}
    $plan.EspId = [guid]::NewGuid()
    $plan.EspPart = @{PartitionNumber=1; Offset=1MB; Size=160MB}
    Initialize-TestBoot $plan.EspId $plan.EspPart
    $default = Get-AnathemaMenu $plan
    $menu = Get-AnathemaMenu $plan macos
    if ($default.After.BootOrder -ne '0700000001000000' -or $menu.After.BootOrder -ne '0700000000000100' -or
        !$default.Settings.StartsWith("default=other") -or !$menu.Settings.StartsWith("default=macos")) {
        throw 'Wrong menu defaults'
    }
    [IO.File]::WriteAllText("$stage\long.cfg",$menu.Settings.Replace('Windows Boot Manager',('W' * 64)))
    $null = Read-StartSettings "$stage\long.cfg"
    Assert-BootVariables $menu.Before
    $script:failOrder = $true
    Expect-Refusal { Set-AnathemaMenu $menu } 'Firmware refused'
    Undo-AnathemaMenu $menu
    $script:failOrder = $false
    Set-AnathemaMenu $menu
    Assert-BootVariables $menu.After
    Undo-AnathemaMenu $menu
    # An entry of ours outside BootOrder, above a free number, is reused and not created twice.
    $script:bootVars.Boot0005 = $menu.After[$menu.Key]
    $again = Get-AnathemaMenu $plan macos
    if ($again.Key -cne 'Boot0005' -or $again.After.ContainsKey('Boot0000') -and $again.After.Boot0000) {
        throw "Second Anathema entry planned at $($again.Key)"
    }
    $script:bootVars.Remove('Boot0005')
    function Record($Name, [guid]$Vendor, [switch]$Last) {
        $text = [Text.Encoding]::Unicode.GetBytes("$Name`0")
        $next = if ($Last) { 0 } else { [math]::Ceiling((20 + $text.Length) / 4) * 4 }
        $record = [byte[]]::new($(if ($Last) { 20 + $text.Length } else { $next }))
        [BitConverter]::GetBytes([uint32]$next).CopyTo($record,0)
        $Vendor.ToByteArray().CopyTo($record,4)
        $text.CopyTo($record,20)
        return ,$record
    }
    $global = [guid]'8be4df61-93ca-11d2-aa0d-00e098032b8c'
    [byte[]]$list = (Record 'Boot0005' $global) + (Record 'Boot0001' ([guid]::NewGuid())) +
        (Record 'BootCurrent' $global) + (Record 'BootOrder' $global) + (Record 'Boot00AF' $global -Last)
    $names = [Anathema.Firmware]::ParseBootNames($list) -join ' '
    if ($names -cne 'Boot0005 Boot00AF') { throw "Wrong boot names: $names" }
    Expect-Refusal { [Anathema.Firmware]::ParseBootNames((Record 'Boot0000' $global -Last)) } 'lacks BootOrder'
    Expect-Refusal { [Anathema.Firmware]::ParseBootNames($list[0..30]) } 'Damaged firmware'
    # A failed installation restores the entries. A published one keeps them.
    $state = @{ Published=$false }
    Expect-Refusal { Invoke-AnathemaInstall $menu $state { Set-AnathemaMenu $menu; throw 'write failed' } 3>$null } 'write failed'
    Assert-BootVariables $menu.Before
    $state.Published = $true
    Expect-Refusal { Invoke-AnathemaInstall $menu $state { Set-AnathemaMenu $menu; throw 'after publishing' } } 'after publishing'
    Assert-BootVariables $menu.After
    Undo-AnathemaMenu $menu
    # A refused undo still reports the first error and the way out.
    $state.Published = $false
    $warnings = [Collections.ArrayList]::new()
    Expect-Refusal {
        Invoke-AnathemaInstall $menu $state {
            Set-AnathemaMenu $menu
            $script:failOrder = $true
            throw 'write failed'
        } 3>&1 | ForEach-Object { [void]$warnings.Add("$_") }
    } 'write failed'
    if ($warnings.Count -ne 2 -or $warnings[0] -notlike '*Could not restore*' -or $warnings[1] -notlike '*After a cut*') {
        throw "Wrong warnings after a refused undo: $warnings"
    }
    $script:failOrder = $false
    Write-AnathemaVariable BootOrder $menu.Before.BootOrder
    Assert-BootVariables $menu.Before
    # Ctrl+C is a pipeline stop. Run one for real in a second runspace on the same simulated firmware.
    function Test-Stop([scriptblock]$Action, $Argument) {
        $shared = [hashtable]::Synchronized(@{ Waiting=$false; Argument=$Argument })
        $shell = [powershell]::Create()
        try {
            [void]$shell.AddScript({
                param($Root, $Variables, $Shared, $Action)
                . "$Root\Plan.ps1"
                . "$Root\Test-Menu.ps1"
                $script:bootVars = $Variables
                $script:failOrder = $false
                & ([scriptblock]::Create($Action)) $Shared
            }).AddArgument($PSScriptRoot).AddArgument($script:bootVars).AddArgument($shared).AddArgument("$Action")
            $running = $shell.BeginInvoke()
            while (!$shared.Waiting) {
                if ($running.IsCompleted) { $shell.EndInvoke($running); throw "Ended early: $($shell.Streams.Error)" }
                Start-Sleep -Milliseconds 20
            }
            $shell.Stop()
        } finally { $shell.Dispose() }
    }
    Test-Stop {
        param($Shared)
        $menu = $Shared.Argument
        Invoke-AnathemaInstall $menu @{ Published=$false } {
            Set-AnathemaMenu $menu
            $Shared.Waiting = $true
            while ($true) { Start-Sleep -Milliseconds 20 }
        }
    } $menu
    Assert-BootVariables $menu.Before
    Add-AnathemaMenu $menu $files $receipt
    $oldIdentity = [IO.File]::ReadAllText("$Fixture\apfs.img.identity")
    $usbArgs = "$stage\esp\anathema\xargs.txt"
    $proof = Get-AnathemaBootProof $efi $oldIdentity $usbArgs
    if ($proof -ne $receipt.boot['anathema/xargs.txt']) { throw 'Previous USB arguments changed' }
    Expect-Refusal { Get-AnathemaBootProof $efi $oldIdentity $null } 'previous Anathema'
    foreach ($argsText in "rd=uuid boot-uuid=$([guid]::NewGuid())","rd=disk0 rd=uuid boot-uuid=$uuid",
                           "rd=uuid boot-uuid=$uuid boot-uuid=$uuid","boot-uuid=$uuid") {
        [IO.File]::WriteAllText("$stage\bad.txt",$argsText)
        Expect-Refusal { Get-AnathemaBootProof $efi $oldIdentity "$stage\bad.txt" } 'Previous boot UUID'
    }
    Assert-EspSpace $plan $files
    $small = $plan.Clone()
    $small.Free = 1MB
    Expect-Refusal { Assert-EspSpace $small $files } 'EFI needs'
    $temp = [IO.Path]::Combine($efi, 'ana-staging')
    Copy-AnathemaBootFiles $files $temp $receipt.boot
    Assert-AnathemaBootCopy $temp $receipt.boot
    [IO.File]::WriteAllText("$temp\anathema\xargs-try.txt",'override')
    Expect-Refusal { Assert-AnathemaBootCopy $temp $receipt.boot } 'Unexpected temporary'
    [IO.File]::Delete("$temp\anathema\xargs-try.txt")
    [IO.File]::WriteAllText("$temp\anathema\xkernel",'changed')
    Expect-Refusal { Assert-AnathemaBootCopy $temp $receipt.boot } 'Temporary boot file changed'
    [IO.File]::Copy($files['anathema\xkernel'],"$temp\anathema\xkernel",$true)
    Assert-AnathemaBootCopy $temp $receipt.boot
    # What a cut leaves behind goes away. Anything with other files, or with the record of a started write, stays.
    $left = "ana-$([guid]::NewGuid())"
    foreach ($name in $left,'ana-aaaaaaaa','ana-bbbbbbbb','ana-cccccccc','anaconda') {
        [void][IO.Directory]::CreateDirectory("$efi\$name\anathema")
        [IO.File]::WriteAllText("$efi\$name\anathema\xkernel",'half')
    }
    [IO.File]::WriteAllText("$efi\ana-bbbbbbbb\started.json",'{}')
    [IO.File]::WriteAllText("$efi\ana-cccccccc\anathema\notes.txt",'keep')
    [IO.Directory]::Move($temp,"$stage\aside")
    Remove-AnathemaLeftovers $efi 3>$null
    [IO.Directory]::Move("$stage\aside",$temp)
    $names = ([IO.DirectoryInfo]::new($efi).GetDirectories('ana*').Name | Sort-Object) -join ' '
    if ($names -cne 'ana-bbbbbbbb ana-cccccccc ana-staging anaconda') { throw "Wrong folders left on the ESP: $names" }
    foreach ($name in 'ana-bbbbbbbb','ana-cccccccc','anaconda') { [IO.Directory]::Delete("$efi\$name",$true) }
    $conflict = [IO.Directory]::CreateDirectory("$efi\EFI\Anathema")
    Expect-Refusal { Publish-AnathemaBootFiles $temp $plan } 'Existing'
    if ([IO.Directory]::Exists("$efi\anathema") -or !(Test-Path -LiteralPath "$temp\EFI\Anathema\BOOTX64.EFI")) {
        throw 'An EFI conflict should leave both temporary directories intact'
    }
    $conflict.Delete()
    Publish-AnathemaBootFiles $temp $plan
    Expect-Refusal { Assert-EspSpace $plan $files } 'Existing'
    Expect-Refusal { Get-AnathemaBootProof $efi $oldIdentity $usbArgs } 'Existing'
    if ((Get-AnathemaMenu $plan).Settings -cne $menu.Settings) { throw 'Reinstall lost menu choice' }
    $replace = $plan.Clone()
    $replace.Previous = $oldIdentity
    [void][IO.Directory]::CreateDirectory("$efi\anathema\firmware-acpi")
    foreach ($log in 'boot.log','kernel-prev.log','firmware-acpi\DSDT.aml','firmware-acpi\SSDT-2-OEM.aml') {
        [IO.File]::WriteAllText("$efi\anathema\$log",'previous boot')
    }
    [IO.File]::WriteAllText("$efi\anathema\wanted-build.txt","26C62`n")
    foreach ($file in 'drivers\Some.kext.tar.prev','wanted\manifest.json.sig.new') {
        [void][IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName("$efi\anathema\$file"))
        [IO.File]::WriteAllText("$efi\anathema\$file",'proof')
    }
    [IO.File]::WriteAllText("$efi\anathema\wanted\personal.tar",'keep')
    Expect-Refusal { Get-AnathemaBootProof $efi $oldIdentity $null } 'Unexpected file'
    [IO.File]::Delete("$efi\anathema\wanted\personal.tar")
    $backup = "$efi\EFI\Anathema\BOOTX64.EFI.prev"
    [IO.File]::WriteAllText($backup,'MZ foreign')
    Expect-Refusal { Get-AnathemaBootProof $efi $oldIdentity $null } 'Unrecognized previous'
    [IO.File]::Copy("$efi\EFI\Anathema\BOOTX64.EFI",$backup,$true)
    foreach ($name in 'watchdog','xreport','xpatch-amd','xbootlog','no-usb-map','xcpu.txt.prev-absent') {
        [IO.File]::WriteAllText("$efi\anathema\$name",'')
    }
    foreach ($name in 'xkc.bin.prev','xkernel.new','update-undo') {
        [IO.File]::WriteAllText("$efi\anathema\$name",'saved')
    }
    foreach ($name in 'personal.prev','xkernel.prev.new','update-other','xreport2') {
        [IO.File]::WriteAllText("$efi\anathema\$name",'keep')
        Expect-Refusal { Get-AnathemaBootProof $efi $oldIdentity $null } 'Unexpected previous'
        [IO.File]::Delete("$efi\anathema\$name")
    }
    $trial = "$efi\anathema\xargs-try.txt"
    [IO.File]::WriteAllText($trial,"rd=uuid boot-uuid=$([guid]::NewGuid())")
    Expect-Refusal { Get-AnathemaBootProof $efi $oldIdentity $null } 'Previous boot UUID'
    [IO.File]::WriteAllText($trial,('rd=uuid boot-uuid="{0}" anathema.update=1' -f $uuid))
    [IO.File]::Copy($trial,"$efi\anathema\xargs.txt.prev")
    $replace.BootProof = Get-AnathemaBootProof $efi $oldIdentity $null
    [IO.File]::WriteAllText("$efi\anathema\xreport",'1')
    Expect-Refusal { Assert-AnathemaBootProof $replace } 'boot files changed'
    [IO.File]::WriteAllText("$efi\anathema\xreport",'')
    Assert-EspSpace $replace $files
    [IO.File]::WriteAllText("$efi\anathema\foreign.txt",'keep')
    Expect-Refusal { Assert-AnathemaBootProof $replace } 'Unexpected previous'
    [IO.File]::Delete("$efi\anathema\foreign.txt")
    [IO.File]::WriteAllText("$efi\anathema\firmware-acpi\other.txt",'keep')
    Expect-Refusal { Assert-AnathemaBootProof $replace } 'Unexpected file'
    [IO.File]::Delete("$efi\anathema\firmware-acpi\other.txt")
    [IO.File]::WriteAllText("$efi\anathema\xkernel",'changed')
    Expect-Refusal { Assert-AnathemaBootProof $replace } 'boot files changed'
    [IO.File]::Copy($files['anathema\xkernel'],"$efi\anathema\xkernel",$true)
    [IO.File]::WriteAllText("$efi\EFI\Anathema\BOOTX64.EFI",'MZ foreign')
    Expect-Refusal { Assert-AnathemaBootProof $replace } 'Unrecognized previous'
    [IO.File]::Copy($files['EFI\Anathema\BOOTX64.EFI'],"$efi\EFI\Anathema\BOOTX64.EFI",$true)
    # Force publication of the new loader to fail and verify the two old paths are restored.
    Copy-AnathemaBootFiles $files $temp $receipt.boot
    [IO.Directory]::Move("$temp\EFI\Anathema","$temp\other")
    Expect-Refusal { Publish-AnathemaBootFiles $temp $replace } 'Move'
    Assert-AnathemaBootProof $replace
    [IO.Directory]::Move("$temp\other","$temp\EFI\Anathema")
    # Ctrl+C between the moves must put the old folders back too.
    Test-Stop {
        param($Shared)
        function Sync-AnathemaEsp([string]$Esp) {
            if (++$script:synced -eq 3) { $Shared.Waiting = $true; while ($true) { Start-Sleep -Milliseconds 20 } }
        }
        $script:synced = 0
        Publish-AnathemaBootFiles $Shared.Argument[0] $Shared.Argument[1]
    } @($temp,$replace)
    Assert-AnathemaBootProof $replace
    Assert-AnathemaBootCopy $temp $receipt.boot
    Publish-AnathemaBootFiles $temp $replace
    if ([IO.File]::Exists("$efi\anathema\boot.log")) { throw 'Old log published with the new system' }
    $archived = @([IO.Directory]::GetDirectories($efi,'anathema-previous-*') | Where-Object {
        [IO.File]::Exists("$_\anathema\xargs.txt")
    })
    if ($archived.Count -ne 1 -or (Get-AnathemaBootProof $archived[0] $oldIdentity $null) -cne $replace.BootProof) {
        throw 'Previous boot files lost during reinstall'
    }
    if ([IO.File]::ReadAllText("$efi\EFI\Microsoft\Boot\bootmgfw.efi") -ne 'MZwindows' -or
        [IO.File]::ReadAllText("$efi\EFI\BOOT\BOOTX64.EFI") -ne 'fallback' -or
        (Get-BootFileHash "$efi\EFI\Anathema\BOOTX64.EFI") -ne $receipt.boot['EFI/Anathema/BOOTX64.EFI'] -or
        [IO.File]::ReadAllText("$efi\anathema\xcpu.txt").Trim() -ne 'fma avx') {
        throw 'EFI isolation failed'
    }
    [IO.File]::WriteAllText("$stage\esp\anathema\xcpu.txt", 'changed')
    $receipt.boot.Remove('anathema/start.cfg')
    $receipt.boot.Remove('anathema/boot-order-before.txt')
    Expect-Refusal { Get-AnathemaFiles $stage $receipt } 'changed since staging'
    Expect-Refusal { Copy-AnathemaBootFiles $files "$stage\changed" $receipt.boot } 'verification failed'
    [IO.File]::Delete("$stage\esp\anathema\xcpu.txt")
    Expect-Refusal { Get-AnathemaFiles $stage $receipt } 'list changed'
    if ($script:flushes -ne 10) { throw 'Expected flushes after moves and rollback' }
    'Partition policy, extent, APFS UUID, readback hash and EFI isolation passed.'
} finally {
    $dir.Delete($true)
}
