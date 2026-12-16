$physical = @(Get-CimInstance Win32_DiskDrive)
$testVirtual = $env:ANATHEMA_TEST_VIRTUAL_DISK -eq '1'
function Get-BackingFile($d) {
    $f = ''
    if ($d.Location -match '(?i)\.vhdx?$') { $f = [string]$d.Location }
    elseif (Get-Command Get-VHD -ErrorAction SilentlyContinue) {
        try { $f = [string](Get-VHD -DiskNumber $d.Number -ErrorAction Stop).Path } catch { }
    }
    if ($f -match '(?i)\.vhdx?$') { $f } else { '' }
}
$devices = @(Get-Disk | ForEach-Object {
    $d = $_
    $vfile = ''
    # Every disk is described. The app lists only USB disks unless "Show internal drives" is on, and the writer refuses
    # anything that is not removable unless the request says so.
    if ($d.BusType -eq 'File Backed Virtual') {
        if (-not $testVirtual) { return }
        $vfile = Get-BackingFile $d
        if (-not $vfile) { return }
    }
    $n = $d.Number
    $device = $physical | Where-Object Index -eq $n | Select-Object -First 1
    $parts = @()
    if ($d.NumberOfPartitions -gt 0 -and !$d.IsOffline) {
        $parts = @(Get-Partition -DiskNumber $n)
    }
    $volumes = @($parts | ForEach-Object { if ($_.DriveLetter -match '^[a-z]$') { "$($_.DriveLetter):" } })
    $paths = @($parts | ForEach-Object {
        $volume = $_.AccessPaths | Where-Object { $_ -match '^\\\\\?\\Volume\{[a-f0-9-]{36}\}\\$' } | Select-Object -First 1
        if ($volume) { $volume.TrimEnd('\') }
        elseif ($_.DriveLetter -match '^[a-z]$') { "\\.\$($_.DriveLetter):" }
    })
    [pscustomobject]@{
        number=[uint32]$n
        model=if ($vfile) { "Virtual test disk ($([IO.Path]::GetFileName($vfile)))" } else { ([string]$d.FriendlyName).Trim() }
        size=[uint64]$d.Size
        sector=[uint32]$d.LogicalSectorSize
        removable=[bool]($device -and $device.MediaType -eq 'Removable Media')
        system=[bool]($false -ne $d.IsBoot -or $false -ne $d.IsSystem -or @($parts | Where-Object { $_.IsBoot -or $_.IsSystem }).Count -gt 0)
        unavailable=[bool]($false -ne $d.IsReadOnly -or $false -ne $d.IsOffline -or $d.HealthStatus -ne 'Healthy' -or $parts.Count -ne $d.NumberOfPartitions)
        identity=if ($d.UniqueId -or $d.SerialNumber) { "$($d.UniqueId)|$($d.SerialNumber)|$($device.PNPDeviceID)|$($d.Path)" } else { '' }
        layout=(@($parts | Sort-Object PartitionNumber | ForEach-Object { "$($_.Offset)/$($_.Size)/$($_.Guid)" }) -join ',')
        volumes=$volumes
        paths=$paths
        virtualTest=[bool]$vfile
        bus=if ($vfile) { 'USB' } else { [string]$d.BusType }
    }
})
ConvertTo-Json -InputObject $devices -Compress -Depth 4
