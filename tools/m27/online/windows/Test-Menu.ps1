# Dot sourced only by tests. No native firmware calls, even in the VHDX test.
function Initialize-TestBoot([guid]$EspId,$Part) {
    $utf = [Text.Encoding]::Unicode
    $label = $utf.GetBytes("Windows Boot Manager`0")
    $path = $utf.GetBytes("\EFI\Microsoft\Boot\bootmgfw.efi`0")
    $hd = [byte[]]@(4,1,42,0) + [BitConverter]::GetBytes([uint32]$Part.PartitionNumber) +
          [BitConverter]::GetBytes([uint64]($Part.Offset / 512)) + [BitConverter]::GetBytes([uint64]($Part.Size / 512))
    $nodes = $hd + $EspId.ToByteArray() + @(2,2,4,4) + [BitConverter]::GetBytes([uint16]($path.Length+4)) + $path + @(127,255,4,0)
    $value = [BitConverter]::GetBytes([uint16]$nodes.Length) + $label + $nodes
    $script:bootVars = @{BootOrder='070000000100'; Boot0001='0700000001000000'+[Convert]::ToHexString([byte[]]$value)}
    $script:failOrder = $false
}
function Read-AnathemaVariable($Name) { $script:bootVars[$Name] }
function Read-AnathemaBootNames { @($script:bootVars.Keys) -cmatch '\ABoot[0-9A-F]{4}\z' }
function Write-AnathemaVariable($Name, $Value) {
    if ($script:failOrder -and $Name -eq 'BootOrder') { return }
    if ($Value) { $script:bootVars[$Name] = $Value } else { $script:bootVars.Remove($Name) }
}
