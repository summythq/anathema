# Shared by the console installer and the disposable-media tests.
function Assert-UniqueDisk($Disk, $Attached) {
    $serial = ([string]$Disk.SerialNumber).Trim()
    if (!$serial -or !$Disk.Guid -or [guid]$Disk.Guid -eq [guid]::Empty) {
        throw 'A disk serial number and GPT disk ID are required.'
    }
    foreach ($other in $Attached) {
        if ($other.Number -eq $Disk.Number) { continue }
        # Windows can take a clone offline before exposing its GPT identity.
        if (!$other.Guid -and $other.OfflineReason -in 'Collision',4 -and $other.Size -eq $Disk.Size) {
            throw 'An attached disk of this size is offline due to an ID collision. Disconnect the clone before installing.'
        }
        if ($other.Guid -and [guid]$other.Guid -eq [guid]$Disk.Guid) {
            throw 'Another attached drive has the same GPT disk ID. Disconnect the clone before installing.'
        }
        if (([string]$other.SerialNumber).Trim() -eq $serial) {
            throw 'The disk serial number is not unique. Disconnect the other drive before installing.'
        }
    }
}

function Get-AnathemaTableProof($Part, $Attached, [guid]$ChangingType, [guid]$Type = $Part.GptType) {
    $matchesDisk = @($Attached | Where-Object Number -eq $Part.DiskNumber)
    if ($matchesDisk.Count -ne 1) { throw 'Disk missing or ambiguous.' }
    $disk = $matchesDisk[0]
    Assert-UniqueDisk $disk $Attached
    if ($disk.LogicalSectorSize -ne 512 -or $disk.IsOffline -or $disk.IsReadOnly) {
        throw 'Expected an online, writable disk with 512-byte sectors.'
    }
    $proof = [Anathema.Partition]::DiskProof($disk.Number,$disk.Size,$disk.Guid,$Part.Guid,$Type,
        $Part.Offset,$Part.Size,$ChangingType)
    return "$($disk.SerialNumber.Trim())/$proof"
}

function Assert-AnathemaTables($Plan, [switch]$Converted) {
    $attached = @(Get-Disk -ErrorAction Stop)
    $type = if ($Converted) { '7c3457ef-0000-11aa-aa11-00306543ecac' } else { $Plan.TargetPart.GptType }
    if ((Get-AnathemaTableProof $Plan.TargetPart $attached $Plan.PartitionId $type) -ne $Plan.TargetProof -or
        (Get-AnathemaTableProof $Plan.EspPart $attached $Plan.EspTypeChange) -ne $Plan.EspProof) {
        throw 'Disk identity or GPT changed since confirmation.'
    }
}

function Assert-AnathemaPartition($Disk, $Part) {
    if ($Disk.PartitionStyle -ne 'GPT' -or $Disk.BusType -notin @('SATA','NVMe','ATA') -or
        $Disk.IsOffline -or $Disk.IsReadOnly -or $Disk.LogicalSectorSize -ne 512 -or
        !$Disk.UniqueId -or $Disk.Number -ne $Part.DiskNumber) {
        throw 'Expected one online internal GPT disk with 512-byte logical sectors.'
    }
    if ($Part.IsBoot -or $Part.IsSystem -or $Part.IsReadOnly -or $Part.IsHidden -or $Part.IsOffline -or
        $Part.DriveLetter -eq $env:SystemDrive[0] -or !$Part.Guid -or [guid]$Part.Guid -eq [guid]::Empty -or
        $Part.Offset -le 0 -or
        $Part.Size -lt 40GB -or $Part.Size -gt 512GB -or $Part.Size % 4096 -or $Part.Offset % 4096) {
        throw 'Select a dedicated, 4 KiB-aligned partition of 40 to 512 GiB, never Windows or EFI.'
    }
}

function Assert-AnathemaTarget($Disk, $Part, $Volume, $Encryption, $Entries) {
    Assert-AnathemaPartition $Disk $Part
    if ([guid]$Part.GptType -ne [guid]'ebd0a0a2-b9e5-4433-87c0-68b6b72699c7') {
        throw 'Fresh installation requires an empty basic data partition.'
    }
    if ($Volume.DriveType -ne 'Fixed' -or $Volume.DriveLetter -ne $Part.DriveLetter -or
        $Volume.FileSystem -ne 'NTFS' -or $Volume.FileSystemLabel -cne 'ANATHEMA' -or
        $Volume.HealthStatus -ne 'Healthy' -or $Encryption -ne 'FullyDecrypted' -or
        $Volume.Path -notmatch '^\\\\\?\\Volume\{[0-9a-f-]{36}\}\\$') {
        throw 'Expected a healthy, fully decrypted NTFS volume labeled ANATHEMA.'
    }
    foreach ($entry in $Entries) {
        if ($entry.Name -notin @('System Volume Information','$RECYCLE.BIN') -or
            !$entry.PSIsContainer -or ($entry.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
            throw 'Target contains files or links. Only an empty partition may be used.'
        }
    }
}

function Assert-AnathemaReinstall($Disk, $Part) {
    Assert-AnathemaPartition $Disk $Part
    if ($Part.PartitionNumber -le 0 -or [guid]$Part.GptType -ne [guid]'7c3457ef-0000-11aa-aa11-00306543ecac' -or
        ($Part.DriveLetter -and $Part.DriveLetter -ne [char]0) -or
        ($Part.AccessPaths | Where-Object { $_ -and $_ -notmatch '^\\\\\?\\Volume\{[0-9a-f-]{36}\}\\$' })) {
        throw 'Reinstall requires an unmounted APFS partition without a drive letter. Remove only that letter in Disk Management. Never format an installed volume.'
    }
}

function Remove-ConvertedLetter($Part, [char]$Letter) {
    if (![int]$Part.DriveLetter) { return }
    if ($Part.DriveLetter -ne $Letter -or $Part.IsSystem -or $Part.IsBoot -or
        [guid]$Part.GptType -ne [guid]'7c3457ef-0000-11aa-aa11-00306543ecac') { throw 'Unexpected converted partition.' }
    Remove-PartitionAccessPath -InputObject $Part -AccessPath "$Letter`:\" -ErrorAction Stop
    $after = Get-Partition -DiskNumber $Part.DiskNumber -PartitionNumber $Part.PartitionNumber -ErrorAction Stop
    if ($after.Guid -ne $Part.Guid -or [int]$after.DriveLetter) { throw 'Could not remove converted drive letter.' }
}

function Get-AnathemaEsp($Part) {
    if (!$Part.Guid -or [guid]$Part.Guid -eq [guid]::Empty -or $Part.IsOffline -or $Part.IsReadOnly -or
        [guid]$Part.GptType -ne [guid]'c12a7328-f81f-11d2-ba4b-00a0c93ec93b') {
        throw 'Expected a writable EFI system partition.'
    }
    $volumes = @(Get-Volume -Partition $Part -ErrorAction SilentlyContinue)
    if ($volumes.Count -gt 1) { throw 'Ambiguous EFI volume.' }
    if ($volumes.Count -eq 1 -and $volumes[0].Path) {
        $path = $volumes[0].Path
    } else {
        $path = [Anathema.Partition]::ResolveEsp($Part.DiskNumber, $Part.PartitionNumber)
    }
    if ($path -notmatch '^\\\\\?\\Volume\{[0-9a-f-]{36}\}\\$' -or
        ![IO.File]::Exists($path + 'EFI\Microsoft\Boot\bootmgfw.efi')) {
        throw 'Windows EFI volume is inaccessible. No boot files will be replaced.'
    }
    $free = [Anathema.Partition]::EspSpace([guid]$path.Substring(10,38),$Part.DiskNumber,$Part.Offset,$Part.Size)
    return [pscustomobject]@{Path=$path; SizeRemaining=$free}
}

function Get-AnathemaPlan([char]$Letter, [switch]$Reinstall, [uint32]$DiskNumber, [uint32]$PartitionNumber,
                          [string]$PreviousArgs) {
    $previous = $null
    $volumeId = $null
    if ($Reinstall) {
        if (!$PartitionNumber -or !$PSBoundParameters.ContainsKey('DiskNumber') -or $Letter) {
            throw 'Identify the APFS partition by disk and partition number.'
        }
        $p = Get-Partition -DiskNumber $DiskNumber -PartitionNumber $PartitionNumber -ErrorAction Stop
        $disk = Get-Disk -Number $DiskNumber -ErrorAction Stop
        Assert-AnathemaReinstall $disk $p
        if ($p.PartitionNumber -ne $PartitionNumber -or $disk.Number -ne $DiskNumber) { throw 'Partition changed' }
        $previous = [Anathema.Partition]::ProbeInstalled($disk.Number,$p.PartitionNumber,$p.Guid,$p.Offset,$p.Size)
    } else {
        if (!$Letter -or $PreviousArgs) { throw 'Fresh installation requires a drive letter.' }
        $p = Get-Partition -DriveLetter $Letter -ErrorAction Stop
        $disk = Get-Disk -Number $p.DiskNumber -ErrorAction Stop
        $vol = Get-Volume -DriveLetter $Letter -ErrorAction Stop
        $root = "$Letter" + ':\'
        $enc = Get-BitLockerVolume -MountPoint $root.Substring(0,2) -ErrorAction Stop
        $entries = @(Get-ChildItem -LiteralPath $root -Force -ErrorAction Stop)
        Assert-AnathemaTarget $disk $p $vol $enc.VolumeStatus $entries
        foreach ($entry in $entries) {
            if ($entry.Name -eq '$RECYCLE.BIN' -and
                (Get-ChildItem -LiteralPath $entry.FullName -Force -ErrorAction Stop)) {
                throw 'Recycle bin is not empty.'
            }
        }
        $volumeId = [guid]$vol.Path.Substring(10,38)
    }
    $attached = @(Get-Disk -ErrorAction Stop)
    $targetProof = Get-AnathemaTableProof $p $attached $p.Guid
    $system = @(Get-Partition | Where-Object { $_.IsSystem -and
        [guid]$_.GptType -eq [guid]'c12a7328-f81f-11d2-ba4b-00a0c93ec93b' })
    if ($system.Count -ne 1) { throw 'Cannot identify one Windows system ESP.' }
    $changing = if ($system[0].DiskNumber -eq $disk.Number) { $p.Guid } else { [guid]::Empty }
    $espProof = Get-AnathemaTableProof $system[0] $attached $changing
    $esp = Get-AnathemaEsp $system[0]
    [pscustomobject]@{
        Disk = $disk.Number
        DiskId = $disk.UniqueId
        TargetPart = $p
        TargetProof = $targetProof
        EspPart = $system[0]
        EspProof = $espProof
        EspTypeChange = $changing
        Model = $disk.FriendlyName
        Serial = $disk.SerialNumber
        Number = $p.PartitionNumber
        Offset = $p.Offset
        Bytes = $p.Size
        PartitionId = $p.Guid
        VolumeId = $volumeId
        Previous = $previous
        PreviousArgs = $PreviousArgs
        BootProof = Get-AnathemaBootProof $esp.Path $previous $PreviousArgs
        EspId = $system[0].Guid
        Esp = $esp.Path
        Free = $esp.SizeRemaining
    }
}

function Assert-SamePlan($Before, $After) {
    foreach ($key in 'Disk','Serial','DiskId','TargetProof','EspProof','Number','PartitionId','Offset','Bytes','VolumeId','EspId','Esp',
                     'Previous','PreviousArgs','BootProof') {
        if ($Before.$key -ne $After.$key) { throw "Target changed ($key). Stop and inspect the disks." }
    }
}

function Get-AnathemaReceipt([string]$Stage, [long]$Bytes) {
    $receipt = [IO.File]::ReadAllText([IO.Path]::Combine($Stage, 'partition.json')) | ConvertFrom-Json -AsHashtable
    $uuid = [IO.File]::ReadAllText([IO.Path]::Combine($Stage, 'volume-uuid')).Trim()
    if ($receipt.version -ne 2 -or $receipt.bytes -ne $Bytes -or
        $receipt.volume_uuid -ne $uuid -or [guid]::ParseExact($uuid,'D') -eq [guid]::Empty -or
        $receipt.sha256 -notmatch '^[0-9a-f]{64}$' -or $receipt.boot -isnot [Collections.IDictionary]) {
        throw 'Staging receipt does not match the requested partition or volume.'
    }
    return $receipt
}

function Test-AnathemaBootArguments([string]$Text, [string]$Uuid) {
    $tokens = $Text.Trim() -split '\s+'
    $roots = @($tokens | Where-Object { $_ -like 'rd=*' })
    $ids = @($tokens | Where-Object { $_ -like 'boot-uuid=*' })
    return $roots.Count -eq 1 -and $roots[0] -ceq 'rd=uuid' -and $ids.Count -eq 1 -and $ids[0] -eq "boot-uuid=$Uuid"
}

function Get-AnathemaFiles([string]$Stage, $Receipt) {
    $files = [ordered]@{}
    foreach ($name in 'xargs.txt','xkernel','xkc.bin','xcp.bin','xcp2.bin','xcp3.bin','xmark.bin','xpatch-amd') {
        $files["anathema\$name"] = [IO.Path]::Combine($Stage, 'esp', 'anathema', $name)
    }
    $cpu = [IO.Path]::Combine($Stage, 'esp', 'anathema', 'xcpu.txt')
    if ([IO.File]::Exists($cpu)) { $files['anathema\xcpu.txt'] = $cpu }
    # xboot resolves \anathema from the ESP it was launched from. Keep both Windows boot paths intact.
    $files['EFI\Anathema\BOOTX64.EFI'] = [IO.Path]::Combine($Stage, 'esp', 'EFI', 'BOOT', 'BOOTX64.EFI')
    $files['EFI\Anathema\menu.efi'] = [IO.Path]::Combine($Stage,'esp','menu.efi')
    $files['EFI\Anathema\.contentVisibility'] = [IO.Path]::Combine($Stage,'esp','.contentVisibility')
    Assert-MenuProgram $files['EFI\Anathema\menu.efi']
    if ([IO.File]::ReadAllText($files['EFI\Anathema\.contentVisibility']) -cne 'Disabled') { throw 'Invalid menu visibility' }
    if (![Text.Encoding]::Latin1.GetString([IO.File]::ReadAllBytes($files['EFI\Anathema\BOOTX64.EFI'])).Contains(
        'anathema-xboot: loader at EFI/BOOT or EFI/Anathema')) { throw 'Loader lacks shared EFI support.' }
    if ($files.Count -ne $Receipt.boot.Count) { throw 'Boot file list changed since staging.' }
    foreach ($entry in $files.GetEnumerator()) {
        $file = [IO.FileInfo]::new($entry.Value)
        if (!$file.Exists -or $file.Length -le 0 -or ($file.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
            throw "Missing, empty or redirected boot file $($entry.Key)"
        }
        if ((Get-BootFileHash $entry.Value) -ne $Receipt.boot[$entry.Key.Replace('\','/')]) {
            throw "Boot file changed since staging: $($entry.Key)"
        }
    }
    $text = [IO.File]::ReadAllText($files['anathema\xargs.txt'])
    if (!(Test-AnathemaBootArguments $text $Receipt.volume_uuid)) {
        throw 'EFI boot UUID mismatch.'
    }
    return $files
}

function Assert-FreeBootPaths([string]$Esp) {
    foreach ($name in 'anathema','EFI\Anathema') {
        $path = [IO.Path]::Combine($Esp, $name)
        if ([IO.Directory]::Exists($path) -or [IO.File]::Exists($path)) {
            throw "Existing $name on the ESP. Refusing to replace it."
        }
    }
}

function Assert-EspSpace($Plan, $Files) {
    Assert-AnathemaBootProof $Plan
    [long]$needed = 16MB
    foreach ($file in $Files.Values) {
        $needed += 64KB
        if ($file -is [byte[]]) { $needed += $file.Length } else { $needed += [IO.FileInfo]::new($file).Length }
    }
    if ($Plan.Free -lt $needed) { throw "EFI needs $needed free bytes including headroom. Back up old Anathema archives off the ESP. Leave other boot files alone." }
}

function Get-BootFileHash([string]$Path) {
    # Extended volume GUID paths need no drive letter or temporary Windows mount.
    $stream = [IO.File]::OpenRead($Path)
    try { [Anathema.Partition]::FileHash($stream) }
    finally { $stream.Dispose() }
}

function Remove-AnathemaLeftovers([string]$Esp) {
    # Folders of installations that were cut off. Only what an installer of ours puts there, and never one with the
    # record of a started write (unfinished.py): that one belongs to a retry from Linux.
    $known = 'anathema','EFI','EFI\Anathema','EFI\Anathema\BOOTX64.EFI','probe','renamed'
    $known += 'EFI\Anathema\menu.efi','EFI\Anathema\.contentVisibility','anathema\start.cfg','anathema\boot-order-before.txt'
    $known += 'xargs.txt','xkernel','xkc.bin','xcp.bin','xcp2.bin','xcp3.bin','xmark.bin','xpatch-amd','xcpu.txt' |
        ForEach-Object { "anathema\$_" }
    foreach ($dir in [IO.DirectoryInfo]::new($Esp).GetDirectories('ana-*')) {
        if ($dir.Name -notmatch '^ana-[0-9a-z_-]{8,36}$' -or ($dir.Attributes -band [IO.FileAttributes]::ReparsePoint)) { continue }
        $foreign = @($dir.GetFileSystemInfos('*', [IO.SearchOption]::AllDirectories) | Where-Object {
            ($_.Attributes -band [IO.FileAttributes]::ReparsePoint) -or
            [IO.Path]::GetRelativePath($dir.FullName, $_.FullName) -notin $known })
        if ($foreign) { Write-Warning "Left alone on the ESP: $($dir.Name)"; continue }
        Write-Host "Removing $($dir.Name) of an unfinished installation from the ESP."
        $dir.Delete($true)
    }
}

function Copy-AnathemaBootFiles($Files, [string]$Root, $Hashes) {
    foreach ($entry in $Files.GetEnumerator()) {
        $dest = [IO.Path]::Combine($Root, $entry.Key)
        [void][IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($dest))
        if ($entry.Value -is [byte[]]) {
            $stream = [IO.File]::Open($dest, [IO.FileMode]::CreateNew, [IO.FileAccess]::Write)
            try { $stream.Write($entry.Value,0,$entry.Value.Length); $stream.Flush($true) }
            finally { $stream.Dispose() }
        } else {
            [IO.File]::Copy($entry.Value, $dest, $false)
        }
        if ((Get-BootFileHash $dest) -ne $Hashes[$entry.Key.Replace('\','/')]) {
            throw "Boot file verification failed for $($entry.Key)"
        }
    }
}

function Assert-AnathemaBootCopy([string]$Root, $Hashes) {
    # xboot can prefer an added xargs-try.txt over the verified arguments.
    # Recheck the entire set that will be moved, including unexpected files.
    $count = 0
    foreach ($dir in 'anathema','EFI\Anathema') {
        foreach ($path in [IO.Directory]::GetFileSystemEntries([IO.Path]::Combine($Root,$dir))) {
            $name = [IO.Path]::Combine($dir, [IO.Path]::GetFileName($path)).Replace('\','/')
            if (!$Hashes.Contains($name)) { throw "Unexpected temporary boot file $name" }
            Assert-AnathemaBootFile $path
            if ((Get-BootFileHash $path) -ne $Hashes[$name]) { throw "Temporary boot file changed $name" }
            $count++
        }
    }
    if ($count -ne $Hashes.Count) { throw 'Missing temporary boot files.' }
}

. "$PSScriptRoot\Previous.ps1"
. "$PSScriptRoot\Menu.ps1"
