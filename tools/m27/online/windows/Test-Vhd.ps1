# Only the Windows CI runner's newly created throwaway disk is used here.
#requires -Version 7.3
#requires -RunAsAdministrator
[CmdletBinding()]
param([Parameter(Mandatory)][string]$Fixture)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
if ($env:GITHUB_ACTIONS -ne 'true' -or $env:RUNNER_ENVIRONMENT -ne 'github-hosted') {
    throw 'This VHD integration test is for a disposable GitHub-hosted Windows runner.'
}
Add-Type -Path "$PSScriptRoot\Partition.cs","$PSScriptRoot\Previous.cs","$PSScriptRoot\Gpt.cs","$PSScriptRoot\Ntfs.cs"
. "$PSScriptRoot\Plan.ps1"
. "$PSScriptRoot\Test-Menu.ps1"
$folder = New-Item -ItemType Directory -Path (Join-Path $env:RUNNER_TEMP ([guid]::NewGuid().ToString()))
$path = Join-Path $folder.FullName 'empty.vhdx'
$tree = New-Item -ItemType Directory -Path (Join-Path $folder.FullName 'tree')
Set-Content -LiteralPath (Join-Path $tree.FullName 'proof') -Value 'MZ APFS validation'
$Fixture = (Get-Item -LiteralPath $Fixture).FullName
$img = Join-Path $Fixture 'apfs.img'
$length = 640MB + 147 * 4096
$receipt = Get-AnathemaReceipt $Fixture $length
$id = $receipt.volume_uuid
$hash = $receipt.sha256

# Diskpart creates a new file only. Resolve the attached VHDX by its unique image path.
$create = Join-Path $folder.FullName 'create.txt'
Set-Content -LiteralPath $create -Encoding ascii -Value ('create vdisk file="' + $path + '" maximum=1536 type=expandable')
diskpart.exe /s $create
if ($LASTEXITCODE -ne 0 -or !(Test-Path -LiteralPath $path)) { throw 'Could not create test VHDX' }
Mount-DiskImage -ImagePath $path -NoDriveLetter | Out-Null
try {
    $disk = Get-DiskImage -ImagePath $path | Get-Disk
    if ($disk.IsSystem -or $disk.IsBoot -or $disk.PartitionStyle -ne 'RAW' -or
        $disk.Size -ne 1536MB -or [string]$disk.BusType -notin @('File Backed Virtual','15')) {
        throw "Unexpected VHDX identity (bus $($disk.BusType))"
    }
    $disk | Initialize-Disk -PartitionStyle GPT
    $other = New-Partition -DiskNumber $disk.Number -Size 96MB -AssignDriveLetter
    $other | Format-Volume -FileSystem NTFS -NewFileSystemLabel 'PRESERVE' -Confirm:$false | Out-Null
    $proof = "$($other.DriveLetter):\proof"
    Set-Content -LiteralPath $proof -Value 'adjacent volume'
    $prior = (Get-FileHash -LiteralPath $proof).Hash
    # Exercise FAT32 by volume GUID on this VHDX alone. Never open the runner's system ESP.
    $efiPart = New-Partition -DiskNumber $disk.Number -Size 200MB -AssignDriveLetter
    $efiPart | Format-Volume -FileSystem FAT32 -NewFileSystemLabel 'EFITEST' -Confirm:$false | Out-Null
    $efi = (Get-Volume -Partition $efiPart).Path
    $dummy = Join-Path $tree.FullName 'proof'
    Copy-AnathemaBootFiles @{'EFI\Microsoft\Boot\bootmgfw.efi'=$dummy} $efi @{ 'EFI/Microsoft/Boot/bootmgfw.efi'=(Get-BootFileHash $dummy) }
    $efiPrior = Get-BootFileHash ($efi + 'EFI\Microsoft\Boot\bootmgfw.efi')
    $temp = [IO.Path]::Combine($efi, 'ana-staging')
    Initialize-TestBoot $efiPart.Guid $efiPart
    $menu = Get-AnathemaMenu @{Esp=$efi; EspId=$efiPart.Guid; EspPart=$efiPart} macos
    $files = Get-AnathemaFiles $Fixture $receipt
    Add-AnathemaMenu $menu $files $receipt
    Copy-AnathemaBootFiles $files $temp $receipt.boot
    # Default alignment rounded this deliberately uneven extent up by 13 APFS blocks.
    $part = New-Partition -DiskNumber $disk.Number -Alignment 4096 -Size $length -AssignDriveLetter
    if ($part.Size -ne $length) { throw "Unexpected test partition length $($part.Size)" }
    $part | Format-Volume -FileSystem NTFS -NewFileSystemLabel 'ANATHEMA' -Confirm:$false | Out-Null
    $vol = Get-Volume -DriveLetter $part.DriveLetter
    Sync-AnathemaEsp $efi
    $disk = Get-DiskImage -ImagePath $path | Get-Disk
    $apfs = '{7c3457ef-0000-11aa-aa11-00306543ecac}'
    $before = [Anathema.Partition]::DiskProof($disk.Number,$disk.Size,$disk.Guid,$part.Guid,$part.GptType,
        $part.Offset,$part.Size,$part.Guid)
    $verify = [Action]{
        if ($before -ne [Anathema.Partition]::DiskProof($disk.Number,$disk.Size,$disk.Guid,$part.Guid,$part.GptType,
            $part.Offset,$part.Size,$part.Guid)) { throw 'GPT changed before write' }
    }
    $publish = [Action]{
        $verify.Invoke()
        Write-Host 'APFS read back. Changing only the VHDX target type.'
        Set-Partition -InputObject $part -GptType $apfs -ErrorAction Stop
        if ($before -ne [Anathema.Partition]::DiskProof($disk.Number,$disk.Size,$disk.Guid,$part.Guid,$apfs,
            $part.Offset,$part.Size,$part.Guid)) { throw 'Unexpected GPT change after readback' }
        Assert-AnathemaBootCopy $temp $receipt.boot
        Assert-BootVariables $menu.After
        Write-Host 'GPT copies verified. Publishing on the VHDX FAT32 volume.'
        Publish-AnathemaBootFiles $temp @{Esp=$efi; Previous=$null; PreviousArgs=$null; BootProof=$null}
    }
    $src = [IO.File]::OpenRead($img)
    try {
        # A late file must be refused even when planning was skipped.
        $sentinel = "$($part.DriveLetter):\before"
        [IO.File]::WriteAllText($sentinel, 'intact')
        try {
            [Anathema.Partition]::Install([guid]$vol.Path.Substring(10,38), $disk.Number,
                $part.Offset, $part.Size, $src, $id, $hash, $verify, $publish)
            throw 'Unexpected success with a late NTFS file'
        } catch {
            if ($_.Exception.Message -notlike '*Target contains files*') { throw }
        }
        Write-Host 'Late NTFS file refused under lock.'
        if ([IO.File]::ReadAllText($sentinel) -ne 'intact') { throw 'Late file lost' }
        [IO.File]::Delete($sentinel)
        $bin = [IO.Directory]::CreateDirectory([IO.Path]::Combine($vol.Path,'$RECYCLE.BIN'))
        $recycled = [IO.Path]::Combine($bin.FullName,'keep.txt')
        [IO.File]::WriteAllText($recycled,'intact')
        try {
            [Anathema.Partition]::Install([guid]$vol.Path.Substring(10,38), $disk.Number,
                $part.Offset, $part.Size, $src, $id, $hash, $verify, $publish)
            throw 'Unexpected success with a nonempty Recycle Bin'
        } catch {
            if ($_.Exception.Message -notlike '*Recycle bin is not empty*') { throw }
        }
        if ([IO.File]::ReadAllText($recycled) -ne 'intact') { throw 'Recycled file lost' }
        [IO.File]::Delete($recycled)
        Write-Host 'Nonempty Recycle Bin refused under lock.'
        try {
            [Anathema.Partition]::Install([guid]$vol.Path.Substring(10,38), $disk.Number,
                $part.Offset, $part.Size, $src, $id, ('0' * 64), $verify, $publish)
            throw 'Unexpected success with a bad digest'
        } catch {
            if ($_.Exception.Message -notlike '*Staged APFS image changed*') { throw }
        }
        Assert-FreeBootPaths $efi
        if (![IO.Directory]::Exists($vol.Path)) { throw 'Failed hash left NTFS inaccessible' }
        $planMenu = [Action]{
            $verify.Invoke()
            Assert-AnathemaBootCopy $temp $receipt.boot
            Set-AnathemaMenu $menu
        }
        $script:failOrder = $true
        try {
            [Anathema.Partition]::Install([guid]$vol.Path.Substring(10,38), $disk.Number,
                $part.Offset, $part.Size, $src, $id, $hash, $planMenu, $publish)
            throw 'Ignored firmware refusal'
        } catch {
            if ($_.Exception.Message -notlike '*Firmware refused*') { throw }
            Undo-AnathemaMenu $menu
        }
        $script:failOrder = $false
        if (![IO.Directory]::Exists($vol.Path)) { throw 'Menu refusal left NTFS inaccessible' }
        [Anathema.Partition]::Install([guid]$vol.Path.Substring(10,38), $disk.Number,
            $part.Offset, $part.Size, $src, $id, $hash, $planMenu, $publish)
    } finally { $src.Dispose() }
    $after = Get-Partition -DiskNumber $disk.Number -PartitionNumber $part.PartitionNumber
    if ([guid]$after.GptType -ne [guid]$apfs -or $after.Guid -ne $part.Guid -or
        $efiPrior -ne (Get-BootFileHash ($efi + 'EFI\Microsoft\Boot\bootmgfw.efi')) -or
        $prior -ne (Get-FileHash -LiteralPath $proof).Hash) { throw 'Unexpected partition change' }
    foreach ($name in $receipt.boot.Keys) {
        if ((Get-BootFileHash ([IO.Path]::Combine($efi, $name.Replace('/','\')))) -ne $receipt.boot[$name]) {
            throw "FAT32 publication failed for $name"
        }
    }
    if ($efiPrior -ne (Get-BootFileHash ($efi + 'EFI\Microsoft\Boot\bootmgfw.efi'))) { throw 'Existing EFI file changed' }
    'APFS readback and GPT type verified. Adjacent NTFS file unchanged. Published boot files verified on FAT32.'
    # Give the private FAT32 volume the same GPT type as a hidden Windows ESP.
    $espType = '{c12a7328-f81f-11d2-ba4b-00a0c93ec93b}'
    Set-Partition -InputObject $efiPart -GptType $espType
    Remove-ConvertedLetter $after $part.DriveLetter
    if ([int](Get-Partition -DiskNumber $disk.Number -PartitionNumber $part.PartitionNumber).DriveLetter) {
        throw 'The APFS volume still has a letter before remount'
    }
    # Reattach to check persistence as well.
    Dismount-DiskImage -ImagePath $path | Out-Null
    Mount-DiskImage -ImagePath $path -NoDriveLetter | Out-Null
    $disk = Get-DiskImage -ImagePath $path | Get-Disk
    $old = Get-Partition -DiskNumber $disk.Number -PartitionNumber $part.PartitionNumber
    if ($disk.IsSystem -or $disk.IsBoot -or $disk.Size -ne 1536MB -or
        [string]$disk.BusType -notin @('File Backed Virtual','15') -or [int]$old.DriveLetter -or
        $old.Guid -ne $part.Guid -or $old.Size -ne $length -or [guid]$old.GptType -ne [guid]$apfs) {
        throw 'Unexpected reattached VHDX or APFS partition'
    }
    $expected = [IO.File]::ReadAllText("$Fixture\apfs.img.identity")
    $found = [Anathema.Partition]::ProbeInstalled($disk.Number,$old.PartitionNumber,$old.Guid,$old.Offset,$old.Size)
    if ($found -cne $expected) { throw 'Unexpected APFS identity after reattach' }
    try {
        [Anathema.Partition]::ProbeInstalled($disk.Number,$old.PartitionNumber,[guid]::NewGuid(),$old.Offset,$old.Size)
        throw 'Unexpected success with a mismatched partition GUID'
    } catch {
        if ($_.Exception.Message -notlike '*confirmed GPT entry*') { throw }
    }
    'Unlettered APFS partition recognized. Changed partition GUID refused.'
    $espPart = Get-Partition -DiskNumber $disk.Number -PartitionNumber $efiPart.PartitionNumber
    if ($espPart.Guid -ne $efiPart.Guid -or [guid]$espPart.GptType -ne [guid]$espType -or $espPart.IsSystem) {
        throw 'Unexpected virtual EFI partition after reattach'
    }
    $volume = Get-AnathemaEsp $espPart
    $efi = $volume.Path
    if ([Anathema.Partition]::ResolveEsp($disk.Number,$espPart.PartitionNumber) -ne $efi) {
        throw 'Could not resolve the hidden EFI volume by its boot manager'
    }
    try {
        [Anathema.Partition]::EspSpace([guid]$efi.Substring(10,38),$disk.Number,$old.Offset,$old.Size)
        throw 'Accepted an incorrect EFI volume extent'
    } catch {
        if ($_.Exception.Message -notlike '*no longer matches*') { throw }
    }
    $plan = @{Esp=$efi; Free=$volume.SizeRemaining; Previous=$found; PreviousArgs=$null
              BootProof=(Get-AnathemaBootProof $efi $found $null)}
    $next = Join-Path $Fixture 'replacement'
    $newReceipt = Get-AnathemaReceipt $next $length
    if ($newReceipt.volume_uuid -eq $id) { throw 'Need a different replacement UUID' }
    $newFiles = Get-AnathemaFiles $next $newReceipt
    $plan.EspId = $espPart.Guid
    $plan.EspPart = $espPart
    $again = Get-AnathemaMenu $plan
    if ($again.Settings -cne $menu.Settings -or $again.Original -cne $menu.Original) { throw 'Reinstall lost menu settings' }
    Add-AnathemaMenu $again $newFiles $newReceipt
    Assert-EspSpace $plan $newFiles
    $temp = [IO.Path]::Combine($efi,'ana-reinstall')
    Copy-AnathemaBootFiles $newFiles $temp $newReceipt.boot
    $src = [IO.File]::OpenRead("$next\apfs.img")
    $publishBoot = [Action]{
        Assert-AnathemaBootCopy $temp $newReceipt.boot
        Publish-AnathemaBootFiles $temp $plan
    }
    $verifyBoot = [Action]{
        Assert-AnathemaBootCopy $temp $newReceipt.boot
        Assert-AnathemaBootProof $plan
        Set-AnathemaMenu $again
    }
    try {
        $proofBefore = $plan.BootProof
        $plan.BootProof = 'stale'
        try {
            [Anathema.Partition]::Reinstall($disk.Number,$old.PartitionNumber,$old.Guid,$old.Offset,$old.Size,
                $found,$src,$newReceipt.volume_uuid,$newReceipt.sha256,$verifyBoot,$publishBoot)
            throw 'Unexpected success with changed EFI files'
        } catch {
            if ($_.Exception.Message -notlike '*Previous boot files changed*') { throw }
        }
        $plan.BootProof = $proofBefore
        try {
            [Anathema.Partition]::Reinstall($disk.Number,$old.PartitionNumber,$old.Guid,$old.Offset,$old.Size,
                ($found + 'changed'),$src,$newReceipt.volume_uuid,$newReceipt.sha256,$verifyBoot,$publishBoot)
            throw 'Unexpected success with a stale checkpoint'
        } catch {
            if ($_.Exception.Message -notlike '*Previous APFS installation changed*') { throw }
        }
        if ([Anathema.Partition]::ProbeInstalled($disk.Number,$old.PartitionNumber,$old.Guid,$old.Offset,$old.Size) -cne $found) {
            throw 'Refused reinstall modified the previous installation'
        }
        [Anathema.Partition]::Reinstall($disk.Number,$old.PartitionNumber,$old.Guid,$old.Offset,$old.Size,
            $found,$src,$newReceipt.volume_uuid,$newReceipt.sha256,$verifyBoot,$publishBoot)
    } finally { $src.Dispose() }
    $newId = [Anathema.Partition]::ProbeInstalled($disk.Number,$old.PartitionNumber,$old.Guid,$old.Offset,$old.Size)
    if ($newId -cne [IO.File]::ReadAllText("$next\apfs.img.identity")) { throw 'Reinstall UUID mismatch' }
    Assert-AnathemaBootCopy $efi $newReceipt.boot
    $archived = [IO.Directory]::GetDirectories($efi, 'anathema-previous-*')
    if ($archived.Length -ne 1 -or (Get-AnathemaBootProof $archived[0] $found $null) -cne $plan.BootProof -or
        $efiPrior -ne (Get-BootFileHash ($efi + 'EFI\Microsoft\Boot\bootmgfw.efi'))) {
        throw 'Existing EFI files changed during reinstall'
    }
    foreach ($name in $newReceipt.boot.Keys) {
        if ((Get-BootFileHash ([IO.Path]::Combine($efi, $name.Replace('/','\')))) -ne $newReceipt.boot[$name]) {
            throw "Reinstalled FAT32 file mismatch for $name"
        }
    }
    $adjacent = Get-Partition -DiskNumber $disk.Number -PartitionNumber $other.PartitionNumber
    $adjacentVolume = Get-Volume -Partition $adjacent
    if ($adjacent.Guid -ne $other.Guid -or (Get-BootFileHash ($adjacentVolume.Path + 'proof')) -ne $prior) {
        throw 'Adjacent volume changed after reinstall'
    }
    'Stale boot files and checkpoint refused. APFS reinstall read back with new UUID and unchanged NTFS neighbor.'
} finally {
    Dismount-DiskImage -ImagePath $path
}
