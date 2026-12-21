# Only patch the reviewed local helper. It contains machine-specific settings
# and stays out of source control. Never replace an unknown/newer version.
function Read-StickSource([string]$Path) {
    $bytes = [IO.File]::ReadAllBytes($Path)
    $sha = [Security.Cryptography.SHA256]::Create()
    try { $hash = [BitConverter]::ToString($sha.ComputeHash($bytes)).Replace('-', '') }
    finally { $sha.Dispose() }
    if ($hash -ne 'F4DE8EEF7E418AFD868929E9379B76077773DE8B316455A5C7C833A156B36314') {
        throw 'Unexpected Stick.ps1 version. Review its changes before updating collect.'
    }
    [Text.Encoding]::UTF8.GetString($bytes)
}

function Get-StickTarget([string]$Source) {
    # Reuse the pinned script's exact serial hash, geometry, USB and boot checks.
    # Load just its two functions, without invoking any scheduled task action.
    $start = $Source.IndexOf('function Get-Sha')
    $selector = $Source.Substring($start, $Source.IndexOf('function Assert-Stable') - $start)
    . ([scriptblock]::Create($selector.Replace('return $v[0]', 'return @{Root=$v[0]; Guid=$p.Guid}')))
    $target = Get-SanDiskVolume
    # Get-Volume -Path omits the hidden ESP on this machine.
    $volume = @(Get-CimInstance Win32_Volume | Where-Object DeviceID -eq $target.Root)
    if ([guid]$target.Guid -eq [guid]::Empty -or $volume.Count -ne 1 -or
        $volume[0].FileSystem -ne 'FAT32') {
        throw 'Expected a FAT32 USB EFI partition with a GPT identifier.'
    }
    $target
}

function Write-NvcleanSetup([string]$Root, [guid]$PartitionId) {
    if ($PartitionId -eq [guid]::Empty) { throw 'Missing partition identifier' }
    $id = $PartitionId.ToString('D').ToUpperInvariant()
    $folder = $Root + 'anathema\nvclean-setup\'
    if (![IO.Directory]::Exists($Root + 'anathema')) { throw 'Missing anathema directory' }
    [void][IO.Directory]::CreateDirectory($folder)
    foreach ($name in 'anathema-nvclean.sh','com.anathema.nvclean-results.plist') {
        $text = [IO.File]::ReadAllText((Join-Path $PSScriptRoot $name)).Replace('@PARTITION_GUID@', $id).Replace("`r`n", "`n")
        [IO.File]::WriteAllText($folder + $name, $text)
        if ([IO.File]::ReadAllText($folder + $name) -cne $text) { throw "Failed to verify $name" }
    }
}

function New-StickSource([string]$Source, [guid]$PartitionId) {
    if ($PartitionId -eq [guid]::Empty) { throw 'Missing partition identifier' }
    $check = 'if ($Action -eq ''collect'' -and [guid]$p.Guid -ne [guid]''' + $PartitionId + ''') {throw ''USB partition changed''}'
    $Source = $Source.Replace('return $v[0]', $check + [Environment]::NewLine + '    return $v[0]')
    $collect = @'
        # Copy only published NVClean snapshots. SYSTEM must never follow an
        # arbitrary tree or use untrusted filenames as destination paths.
        $nvRoot=$vol+'anathema\nvclean-results'
        if ([IO.Directory]::Exists($nvRoot) -and
            !([IO.File]::GetAttributes($nvRoot) -band [IO.FileAttributes]::ReparsePoint)) {
            $snapshots=[IO.DirectoryInfo]::new($nvRoot).EnumerateDirectories() |
                Where-Object { $_.Name -cmatch '\A[0-9]{8}T[0-9]{6}Z\z' -and
                    !($_.Attributes -band [IO.FileAttributes]::ReparsePoint) } |
                Sort-Object Name -Descending | Select-Object -First 20
            $nvCount=0
            foreach ($snapshot in $snapshots) {
                $dest=Join-Path $out ('nvclean-results\'+$snapshot.Name)
                foreach ($name in 'nvclean.history','nvclean.state','nvclean.prev.state','uname.txt','sw_vers.txt','summary.txt') {
                    $file=[IO.FileInfo]::new($nvRoot+'\'+$snapshot.Name+'\'+$name)
                    if (!$file.Exists) {continue}
                    if (($file.Attributes -band [IO.FileAttributes]::ReparsePoint) -or $file.Length -ge 16MB) {
                        Write-Status "Skipped unsafe or oversized $($snapshot.Name)\$name"
                        continue
                    }
                    [void][IO.Directory]::CreateDirectory($dest)
                    $file.CopyTo((Join-Path $dest $name)) | Out-Null
                    $nvCount++
                }
            }
            $got+="nvclean-results ($nvCount files)"
        }
'@
    $anchor = '        $armed=[IO.File]::Exists($try) -or [IO.File]::Exists($kcTry)'
    $patched = $Source.Replace($anchor, $collect + [Environment]::NewLine + $anchor)
    if ($patched -eq $Source -or !$patched.Contains($check)) { throw 'Missing Stick.ps1 patch location' }
    [void][scriptblock]::Create($patched)
    $patched
}
