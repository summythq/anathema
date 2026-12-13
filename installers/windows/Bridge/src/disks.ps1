$physical = @(Get-CimInstance Win32_DiskDrive)
$devices = @(Get-Disk | Where-Object { $_.BusType -eq 'USB' } | ForEach-Object {
    $d = $_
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
        model=([string]$d.FriendlyName).Trim()
        size=[uint64]$d.Size
        sector=[uint32]$d.LogicalSectorSize
        removable=[bool]($device -and $device.MediaType -eq 'Removable Media')
        system=[bool]($false -ne $d.IsBoot -or $false -ne $d.IsSystem -or @($parts | Where-Object { $_.IsBoot -or $_.IsSystem }).Count -gt 0)
        unavailable=[bool]($false -ne $d.IsReadOnly -or $false -ne $d.IsOffline -or $d.HealthStatus -ne 'Healthy' -or $parts.Count -ne $d.NumberOfPartitions)
        identity=if ($d.UniqueId -or $d.SerialNumber) { "$($d.UniqueId)|$($d.SerialNumber)|$($device.PNPDeviceID)|$($d.Path)" } else { '' }
        layout=(@($parts | Sort-Object PartitionNumber | ForEach-Object { "$($_.Offset)/$($_.Size)/$($_.Guid)" }) -join ',')
        volumes=$volumes
        paths=$paths
    }
})
ConvertTo-Json -InputObject $devices -Compress -Depth 4
