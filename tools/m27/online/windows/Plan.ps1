# Shared by the console installer and the disposable-media tests.
function Assert-AnathemaTarget($Disk, $Part, $Volume, $Encryption, $Entries) {
    if ($Disk.PartitionStyle -ne 'GPT' -or $Disk.BusType -notin @('SATA','NVMe','ATA') -or
        $Disk.IsOffline -or $Disk.IsReadOnly -or $Disk.LogicalSectorSize -ne 512 -or
        !$Disk.UniqueId -or $Disk.Number -ne $Part.DiskNumber) {
        throw 'Expected one online internal GPT disk with 512-byte logical sectors.'
    }
    if ($Part.IsBoot -or $Part.IsSystem -or $Part.IsReadOnly -or $Part.IsHidden -or $Part.IsOffline -or
        $Part.DriveLetter -eq $env:SystemDrive[0] -or !$Part.Guid -or
        [guid]$Part.GptType -ne [guid]'ebd0a0a2-b9e5-4433-87c0-68b6b72699c7' -or
        $Part.Size -lt 40GB -or $Part.Size -gt 512GB -or $Part.Size % 1MB -or $Part.Offset % 4096) {
        throw 'Select a dedicated, MiB-sized basic data partition of 40 to 512 GiB, never Windows or EFI.'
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

function Get-AnathemaPlan([char]$Letter) {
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
    $system = @(Get-Partition | Where-Object { $_.IsSystem -and
        [guid]$_.GptType -eq [guid]'c12a7328-f81f-11d2-ba4b-00a0c93ec93b' })
    if ($system.Count -ne 1) { throw 'Cannot identify one Windows system ESP.' }
    $esp = Get-Volume -Partition $system[0] -ErrorAction Stop
    if ($esp.FileSystem -ne 'FAT32' -or $esp.Path -notmatch '^\\\\\?\\Volume\{[0-9a-f-]{36}\}\\$' -or
        ![IO.File]::Exists($esp.Path + 'EFI\Microsoft\Boot\bootmgfw.efi')) {
        throw 'Windows EFI volume is inaccessible. No boot files will be replaced.'
    }
    [pscustomobject]@{
        Disk = $disk.Number
        DiskId = $disk.UniqueId
        Model = $disk.FriendlyName
        Number = $p.PartitionNumber
        Offset = $p.Offset
        Bytes = $p.Size
        SizeMiB = $p.Size / 1MB
        PartitionId = $p.Guid
        VolumeId = [guid]$vol.Path.Substring(10,38)
        EspId = $system[0].Guid
        Esp = $esp.Path
        Free = $esp.SizeRemaining
    }
}

function Assert-SamePlan($Before, $After) {
    foreach ($key in 'Disk','DiskId','Number','PartitionId','Offset','Bytes','VolumeId','EspId','Esp') {
        if ($Before.$key -ne $After.$key) { throw "Target changed ($key). Stop and inspect the disks." }
    }
}

function Get-AnathemaReceipt([string]$Stage, [long]$Bytes) {
    $receipt = [IO.File]::ReadAllText([IO.Path]::Combine($Stage, 'partition.json')) | ConvertFrom-Json -AsHashtable
    $uuid = [IO.File]::ReadAllText([IO.Path]::Combine($Stage, 'volume-uuid')).Trim()
    if ($receipt.version -ne 1 -or $receipt.bytes -ne $Bytes -or
        $receipt.volume_uuid -ne $uuid -or [guid]::ParseExact($uuid,'D') -eq [guid]::Empty -or
        $receipt.sha256 -notmatch '^[0-9a-f]{64}$' -or $receipt.boot -isnot [Collections.IDictionary]) {
        throw 'Staging receipt does not match the requested partition or volume.'
    }
    return $receipt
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
    $tokens = [IO.File]::ReadAllText($files['anathema\xargs.txt']).Trim() -split '\s+'
    $ids = @($tokens | Where-Object { $_ -like 'boot-uuid=*' })
    if ($ids.Count -ne 1 -or $ids[0] -ne "boot-uuid=$($Receipt.volume_uuid)" -or $tokens -cnotcontains 'rd=uuid') {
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
    Assert-FreeBootPaths $Plan.Esp
    [long]$needed = 16MB
    foreach ($file in $Files.Values) { $needed += [IO.FileInfo]::new($file).Length + 64KB }
    if ($Plan.Free -lt $needed) { throw "EFI needs $needed free bytes including headroom. No partitions changed." }
}

function Get-BootFileHash([string]$Path) {
    # Extended volume GUID paths need no drive letter or temporary Windows mount.
    $stream = [IO.File]::OpenRead($Path)
    try { [Anathema.Partition]::FileHash($stream) }
    finally { $stream.Dispose() }
}

function Copy-AnathemaBootFiles($Files, [string]$Root, $Hashes) {
    foreach ($entry in $Files.GetEnumerator()) {
        $dest = [IO.Path]::Combine($Root, $entry.Key)
        [void][IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($dest))
        [IO.File]::Copy($entry.Value, $dest, $false)
        if ((Get-BootFileHash $dest) -ne $Hashes[$entry.Key.Replace('\','/')]) {
            throw "Boot file verification failed for $($entry.Key)"
        }
    }
}

function Publish-AnathemaBootFiles([string]$Temporary, [string]$Esp) {
    # Another installer may have claimed either path during the long partition write.
    # Recheck both before moving anything. Move refuses replacements. The loader goes last.
    Assert-FreeBootPaths $Esp
    foreach ($name in 'anathema','EFI\Anathema') {
        [IO.Directory]::Move([IO.Path]::Combine($Temporary, $name), [IO.Path]::Combine($Esp, $name))
    }
}
