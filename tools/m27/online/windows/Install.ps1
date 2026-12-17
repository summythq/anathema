#requires -Version 7.3
#requires -RunAsAdministrator
[CmdletBinding()]
param(
    [Parameter(Mandatory)][ValidatePattern('^[D-Zd-z]$')][string]$DriveLetter,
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
$letter = $DriveLetter.ToUpperInvariant()
$plan = Get-AnathemaPlan $letter
$plan | Select-Object Model,Disk,Number,PartitionId,SizeMiB,@{n='FreeEfiMiB';e={[math]::Floor($_.Free / 1MB)}} | Format-List
if (!$Stage) {
    if ($Install) { throw 'Installation requires a verified build directory.' }
    Write-Host "Plan only. Run Build.ps1 -SizeMiB $($plan.SizeMiB) as the normal WSL user."
    return
}

Add-Type -Path "$PSScriptRoot\Partition.cs"
$Stage = (Get-Item -LiteralPath $Stage).FullName
$uuid = [IO.File]::ReadAllText([IO.Path]::Combine($Stage, 'volume-uuid')).Trim()
$hash = [IO.File]::ReadAllText([IO.Path]::Combine($Stage, 'apfs.sha256')).Trim()
$files = Get-AnathemaFiles $Stage $uuid
Assert-EspSpace $plan $files
$src = [IO.File]::OpenRead([IO.Path]::Combine($Stage, 'apfs.img'))
try {
    Write-Host 'Checking the complete APFS image and boot UUID...'
    [Anathema.Partition]::CheckImage($src, $plan.Bytes, $uuid, $hash)
    if (!$Install) { Write-Host 'Verified. Plan only. No changes made.'; return }

    Write-Warning "All contents of drive $letter will be lost. Anathema files will be added to the Windows ESP."
    Write-Warning 'Have a backup and any Windows recovery keys available. Anathema relaxes macOS security checks.'
    $phrase = "ERASE $letter $($plan.PartitionId)"
    if ((Read-Host "Type $phrase to install") -cne $phrase) { throw 'Cancelled' }
    $current = Get-AnathemaPlan $letter
    Assert-SamePlan $plan $current
    Assert-EspSpace $current $files

    $temp = [IO.Path]::Combine($plan.Esp, "ana-$([guid]::NewGuid())")
    [void][IO.Directory]::CreateDirectory($temp)
    try {
        # Verify the EFI copy and available space before any destructive I/O.
        Copy-AnathemaBootFiles $files $temp
        Assert-SamePlan $plan (Get-AnathemaPlan $letter)
        Write-Host 'Writing and verifying the selected partition. Do not interrupt.'
        [Anathema.Partition]::Install($plan.VolumeId, $plan.Disk, $plan.Offset, $plan.Bytes, $src, $uuid, $hash)

        $p = Get-Partition -DiskNumber $plan.Disk -PartitionNumber $plan.Number
        if ($p.Guid -ne $plan.PartitionId -or $p.Size -ne $plan.Bytes -or $p.Offset -ne $plan.Offset -or
            $p.IsBoot -or $p.IsSystem -or [guid]$p.GptType -ne [guid]'ebd0a0a2-b9e5-4433-87c0-68b6b72699c7') {
            throw 'Partition identity changed after readback. EFI files were not published.'
        }
        $apfs = '{7c3457ef-0000-11aa-aa11-00306543ecac}'
        Set-Partition -InputObject $p -GptType $apfs -ErrorAction Stop
        $after = Get-Partition -DiskNumber $plan.Disk -PartitionNumber $plan.Number
        if ($after.Guid -ne $plan.PartitionId -or [guid]$after.GptType -ne [guid]$apfs) {
            throw 'APFS partition type verification failed.'
        }
        # Move never replaces a directory. Publish the loader last.
        [IO.Directory]::Move("$temp\anathema", $plan.Esp + 'anathema')
        [IO.Directory]::Move("$temp\EFI\Anathema", $plan.Esp + 'EFI\Anathema')
    } finally {
        [IO.Directory]::Delete($temp, $true)
    }
    Write-Host 'Verified. Use the firmware Boot from EFI file option and select \EFI\Anathema\BOOTX64.EFI.'
    Write-Host 'Windows Boot Manager remains the default. No restart has been requested.'
} finally {
    $src.Dispose()
}
