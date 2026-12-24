#requires -Version 7.3
#requires -RunAsAdministrator
[CmdletBinding(DefaultParameterSetName='Fresh')]
param(
    [Parameter(Mandatory,ParameterSetName='Fresh')][ValidatePattern('^[D-Zd-z]$')][string]$DriveLetter,
    [Parameter(Mandatory,ParameterSetName='Reinstall')][switch]$Reinstall,
    [Parameter(Mandatory,ParameterSetName='Reinstall')][uint32]$DiskNumber,
    [Parameter(Mandatory,ParameterSetName='Reinstall')][ValidateRange(1,128)][uint32]$PartitionNumber,
    [Parameter(ParameterSetName='Reinstall')][string]$PreviousArgs,
    [ValidateSet('other','macos')][string]$First,
    [string]$Stage,
    [switch]$Install
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
. "$PSScriptRoot\Plan.ps1"
if (!(Test-Path -LiteralPath 'HKLM:\SYSTEM\CurrentControlSet\Control\SecureBoot\State') -or
    (Get-ItemPropertyValue 'HKLM:\SYSTEM\CurrentControlSet\Control\SecureBoot\State' 'UEFISecureBootEnabled') -ne 0) {
    throw 'The unsigned loader requires a compatible UEFI configuration. No changes made.'
}
Add-Type -Path "$PSScriptRoot\Firmware.cs","$PSScriptRoot\Partition.cs","$PSScriptRoot\Previous.cs","$PSScriptRoot\Gpt.cs","$PSScriptRoot\Ntfs.cs"
if ($PSCmdlet.ParameterSetName -eq 'Reinstall') {
    if (!$Reinstall) { throw 'Specify -Reinstall explicitly to select an existing installation.' }
    if ($PreviousArgs) { $PreviousArgs = (Get-Item -LiteralPath $PreviousArgs).FullName }
    $selection = @{ Reinstall=$true; DiskNumber=$DiskNumber; PartitionNumber=$PartitionNumber; PreviousArgs=$PreviousArgs }
} else {
    $letter = $DriveLetter.ToUpperInvariant()
    $selection = @{ Letter=$letter }
}
$plan = Get-AnathemaPlan @selection
[Anathema.Firmware]::Enable()
$menu = Get-AnathemaMenu $plan (([string]$First).ToLowerInvariant()) -Prompt:(!$First)
$firstLabel = if ($menu.First -eq 'macos') { 'macOS' } else { ($menu.Settings.Split("`n")[1]).Substring(5) }
Write-Host "Start first: $firstLabel. Other loader: $($menu.Loader)"
$entryAction = if ($menu.Before[$menu.Key]) { 'Reuse' } else { 'Create' }
Write-Host "$entryAction $($menu.Key) Anathema: \EFI\Anathema\menu.efi. No fallback or BootNext changes."
Write-Host "BootOrder now: $(Get-AnathemaOrder $menu.Before.BootOrder)   planned: $(Get-AnathemaOrder $menu.After.BootOrder)"
$plan | Select-Object Model,Serial,Disk,Number,PartitionId,Bytes,EspId,@{n='FreeEfiMiB';e={[math]::Floor($_.Free / 1MB)}} | Format-List
if ($Reinstall) {
    $oldUuid = $plan.Previous.Split(':')[0]
    Write-Warning "Reinstall would erase existing Anathema volume $oldUuid and all its data."
    if (!$PreviousArgs) { Write-Host 'Both existing Anathema boot directories will be archived on the Windows ESP.' }
}
if (!$Stage) {
    if ($Install) { throw 'Installation requires a verified build directory.' }
    Write-Host "Plan only. Run Build.ps1 -SizeBytes $($plan.Bytes) as the normal WSL user."
    return
}

$Stage = (Get-Item -LiteralPath $Stage).FullName
$receipt = Get-AnathemaReceipt $Stage $plan.Bytes
$uuid = $receipt.volume_uuid
$hash = $receipt.sha256
$files = Get-AnathemaFiles $Stage $receipt
Add-AnathemaMenu $menu $files $receipt
Assert-EspSpace $plan $files
$src = [IO.File]::OpenRead([IO.Path]::Combine($Stage, 'apfs.img'))
try {
    Write-Host 'Checking the complete APFS image and boot UUID...'
    [Anathema.Partition]::CheckImage($src, $plan.Bytes, $uuid, $hash)
    if (!$Install) { Write-Host 'Verified. Plan only. No changes made.'; return }

    if ($Reinstall) {
        Write-Warning 'This erases the old system, accounts and data. Saving boot files cannot restore them.'
        $phrase = "REINSTALL $DiskNumber/$PartitionNumber $($plan.PartitionId) $oldUuid"
    } else {
        Write-Warning "All contents of drive $letter will be lost."
        $phrase = "ERASE $letter $($plan.PartitionId)"
    }
    Write-Warning "Erasing partition $($plan.Number), $($plan.Bytes / 1GB) GiB on $($plan.Model), serial $($plan.Serial). Other partitions keep their data."
    Write-Warning 'Anathema boot files will be published on the Windows ESP.'
    Write-Warning 'Have a backup and any Windows recovery keys available. Anathema relaxes macOS security checks.'
    if (!$Reinstall) { Write-Host "After conversion the installer removes the target drive letter $letter if it remains." }
    if ((Read-Host "Type $phrase to install") -cne $phrase) { throw 'Cancelled' }
    $current = Get-AnathemaPlan @selection
    Assert-SamePlan $plan $current
    Assert-EspSpace $current $files

    Remove-AnathemaLeftovers $plan.Esp
    $temp = [IO.Path]::Combine($plan.Esp, "ana-$([guid]::NewGuid())")
    [void][IO.Directory]::CreateDirectory($temp)
    try {
        # Verify the EFI copy and available space before any destructive I/O.
        Copy-AnathemaBootFiles $files $temp $receipt.boot
        Sync-AnathemaEsp $plan.Esp
        Assert-SamePlan $plan (Get-AnathemaPlan @selection)
        Write-Host 'Writing and verifying the selected partition. Do not interrupt.'
        $apfs = '{7c3457ef-0000-11aa-aa11-00306543ecac}'
        $verify = [Action]{
            Assert-AnathemaBootCopy $temp $receipt.boot
            Assert-AnathemaBootProof $plan
            Assert-AnathemaTables $plan
            Set-AnathemaMenu $menu
        }
        $publish = [Action]{
            Assert-AnathemaTables $plan
            if (!$Reinstall) {
                $p = Get-Partition -DiskNumber $plan.Disk -PartitionNumber $plan.Number
                if ($p.Guid -ne $plan.PartitionId -or $p.Size -ne $plan.Bytes -or $p.Offset -ne $plan.Offset -or
                    $p.IsBoot -or $p.IsSystem -or [guid]$p.GptType -ne [guid]'ebd0a0a2-b9e5-4433-87c0-68b6b72699c7') {
                    throw 'Partition identity changed after readback. EFI files were not published.'
                }
                Set-Partition -InputObject $p -GptType $apfs -ErrorAction Stop
            }
            $after = Get-Partition -DiskNumber $plan.Disk -PartitionNumber $plan.Number
            if ($after.Guid -ne $plan.PartitionId -or [guid]$after.GptType -ne [guid]$apfs -or
                $after.Size -ne $plan.Bytes -or $after.Offset -ne $plan.Offset -or $after.IsBoot -or $after.IsSystem) {
                throw 'APFS partition identity verification failed.'
            }
            if (!$Reinstall) { Remove-ConvertedLetter $after $letter }
            Assert-AnathemaTables $plan -Converted
            Assert-AnathemaBootCopy $temp $receipt.boot
            Assert-BootVariables $menu.After
            Publish-AnathemaBootFiles $temp $plan
        }
        if ($Reinstall) {
            [Anathema.Partition]::Reinstall($plan.Disk, $plan.Number, $plan.PartitionId, $plan.Offset,
                $plan.Bytes, $plan.Previous, $src, $uuid, $hash, $verify, $publish)
        } else {
            [Anathema.Partition]::Install($plan.VolumeId, $plan.Disk, $plan.Offset, $plan.Bytes, $src,
                $uuid, $hash, $verify, $publish)
        }
    } catch {
        if ($menu.Changed.Count) { Undo-AnathemaMenu $menu }
        Write-Warning 'The partition or EFI files may be incomplete. Look for the reason first, then see "After a cut" in docs/partition-install.md.'
        throw
    } finally {
        [IO.Directory]::Delete($temp, $true)
    }
    Write-Host 'Verified. The Anathema entry starts \EFI\Anathema\menu.efi. No restart has been requested.'
} finally {
    $src.Dispose()
}
