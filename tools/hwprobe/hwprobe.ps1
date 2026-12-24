# Hardware inventory for Anathema's driver coverage check, on Windows (docs/driver-coverage.md).
# The same "# anathema hwprobe 1" format as hwprobe.sh writes on Linux.
#
#   powershell -ExecutionPolicy Bypass -File hwprobe.ps1            writes .\hwprobe.txt
#   powershell -ExecutionPolicy Bypass -File hwprobe.ps1 FILE       writes FILE
#
# It reads Windows' device list, SMBIOS model names and ACPI table headers. It uses no network. It writes no serial
# numbers, UUIDs or network addresses: device instance ids (which can hold a USB serial number) are used to link
# devices together but never written. Look at the file before you share it.
#
# Untested against real Windows machines so far: if it fails, run hwprobe.sh from a Linux live stick, or let the
# loader write \anathema\hwdump.txt (create an empty \anathema\xhwdump on the stick).
param([string]$Out = "hwprobe.txt")
$ErrorActionPreference = "SilentlyContinue"

function One([object]$v) {
    if ($null -eq $v) { return "" }
    $s = ([string]$v) -replace '[\x00-\x1f\x7f]', ' '
    $s = ($s -creplace '8S[0-9A-Z]{18,}', '(part code)').Trim()    # Lenovo's "8S" part code holds a serial number
    if ($s.Length -gt 80) { $s = $s.Substring(0, 80) }
    return $s
}
$lines = New-Object System.Collections.Generic.List[string]
function W([string]$s) { $lines.Add($s) }
function KV([string]$k, [object]$v) { $t = One $v; if ($t -ne "") { W "$k=$t" } }
function Prop([string]$id, [string]$key) { (Get-PnpDeviceProperty -InstanceId $id -KeyName $key).Data }
function Hex([string]$s, [string]$name) { if ($s -match "$name`_([0-9A-Fa-f]+)") { return $Matches[1].ToLower() } return $null }

W "# anathema hwprobe 1"
W "# source: windows"
W "# no serial numbers, UUIDs or network addresses are collected"
W ""
W "[system]"
W "source=windows"
$cs = Get-CimInstance Win32_ComputerSystem
$bb = Get-CimInstance Win32_BaseBoard
$bios = Get-CimInstance Win32_BIOS
KV cpu ((Get-CimInstance Win32_Processor | Select-Object -First 1).Name)
KV cpus $env:NUMBER_OF_PROCESSORS
if ($cs.TotalPhysicalMemory) { KV memory_kib ([math]::Floor($cs.TotalPhysicalMemory / 1024)) }
KV sys_vendor $cs.Manufacturer
KV product_name $cs.Model
KV product_sku $cs.SystemSKUNumber
KV product_family $cs.SystemFamily
KV board_vendor $bb.Manufacturer
KV board_name $bb.Product
KV board_version $bb.Version
KV bios_vendor $bios.Manufacturer
KV bios_version $bios.SMBIOSBIOSVersion
if ($bios.ReleaseDate) { KV bios_date ($bios.ReleaseDate.ToString("MM/dd/yyyy")) }
W "firmware=$(if ($env:firmware_type) { $env:firmware_type.ToLower() } else { 'unknown' })"

# PCI functions: ids from the hardware id, bus/device/function from the location text, class from the compatible ids
$bdfOf = @{}
foreach ($d in (Get-PnpDevice -PresentOnly | Where-Object { $_.InstanceId -like 'PCI\VEN_*' })) {
    $hw = @(Prop $d.InstanceId 'DEVPKEY_Device_HardwareIds')[0]
    $loc = Prop $d.InstanceId 'DEVPKEY_Device_LocationInfo'
    $bdf = "unknown"
    if ($loc -match 'PCI bus (\d+), device (\d+), function (\d+)') {
        $bdf = "0000:{0:x2}:{1:x2}.{2:x}" -f [int]$Matches[1], [int]$Matches[2], [int]$Matches[3]
    }
    $bdfOf[$d.InstanceId] = $bdf
    $class = $null
    foreach ($c in @(Prop $d.InstanceId 'DEVPKEY_Device_CompatibleIds')) { if ($c -match 'CC_([0-9A-Fa-f]{6})') { $class = $Matches[1].ToLower(); break } }
    $sub = Hex $hw 'SUBSYS'
    W ""
    W "[pci $bdf]"
    KV vendor (Hex $hw 'VEN')
    KV device (Hex $hw 'DEV')
    if ($sub) { KV subsystem_vendor $sub.Substring(4, 4); KV subsystem_device $sub.Substring(0, 4) }
    KV class $class
    KV revision (Hex $hw 'REV')
    KV acpi_path (Prop $d.InstanceId 'DEVPKEY_Device_BiosDeviceName')
    KV driver $d.Service
    KV name $d.FriendlyName
}

# USB devices and their interfaces (composite children carry &MI_nn); the location is the hub port, not the controller
$usb = Get-PnpDevice -PresentOnly | Where-Object { $_.InstanceId -like 'USB\VID_*' }
$n = 0
foreach ($d in ($usb | Where-Object { $_.InstanceId -notmatch '&MI_' })) {
    $hw = @(Prop $d.InstanceId 'DEVPKEY_Device_HardwareIds')[0]
    $vid = Hex $hw 'VID'; $pid_ = Hex $hw 'PID'
    if (-not $vid -or -not $pid_) { continue }
    $n++
    $loc = One (Prop $d.InstanceId 'DEVPKEY_Device_LocationInfo')
    $cls = "00/00/00"
    foreach ($c in @(Prop $d.InstanceId 'DEVPKEY_Device_CompatibleIds')) {
        if ($c -match 'Class_([0-9A-Fa-f]{2})&SubClass_([0-9A-Fa-f]{2})&Prot_([0-9A-Fa-f]{2})') { $cls = "$($Matches[1])/$($Matches[2])/$($Matches[3])".ToLower(); break }
    }
    $ifs = @()
    foreach ($i in ($usb | Where-Object { $_.InstanceId -match '&MI_' -and (Prop $_.InstanceId 'DEVPKEY_Device_Parent') -eq $d.InstanceId })) {
        $mi = [Convert]::ToInt32((Hex (@(Prop $i.InstanceId 'DEVPKEY_Device_HardwareIds')[0]) 'MI'), 16)
        foreach ($c in @(Prop $i.InstanceId 'DEVPKEY_Device_CompatibleIds')) {
            if ($c -match 'Class_([0-9A-Fa-f]{2})&SubClass_([0-9A-Fa-f]{2})&Prot_([0-9A-Fa-f]{2})') { $ifs += "${mi}:$($Matches[1])/$($Matches[2])/$($Matches[3])".ToLower(); break }
        }
    }
    if ($ifs.Count -eq 0 -and $cls -ne "00/00/00") { $ifs += "0:$cls" }
    $c3 = $cls.Split('/')
    W ""
    W "[usb win-$n]"
    KV port $loc
    KV vendor $vid
    KV product $pid_
    KV bcd_device (Hex $hw 'REV')
    W "class=$($c3[0])"; W "subclass=$($c3[1])"; W "protocol=$($c3[2])"
    KV product_name $d.FriendlyName
    KV interfaces ($ifs -join ' ')
}

# HD Audio codecs: HDAUDIO\FUNC_01&VEN_10EC&DEV_0899&SUBSYS_102806B9&REV_1000
foreach ($d in (Get-PnpDevice -PresentOnly | Where-Object { $_.InstanceId -like 'HDAUDIO\FUNC_*' })) {
    $id = $d.InstanceId
    $parent = Prop $id 'DEVPKEY_Device_Parent'
    W ""
    W "[hda win-$((Hex $id 'FUNC'))-$((Hex $id 'VEN'))$((Hex $id 'DEV'))]"
    if ($bdfOf.ContainsKey($parent)) { KV controller $bdfOf[$parent] }
    KV vendor_id ("$(Hex $id 'VEN')$(Hex $id 'DEV')")
    KV subsystem_id (Hex $id 'SUBSYS')
    KV revision_id (Hex $id 'REV')
    KV name $d.FriendlyName
}

# ACPI table headers (the first table of each signature: Windows returns no others)
Add-Type -TypeDefinition @"
using System; using System.Runtime.InteropServices;
public static class Fw {
  [DllImport("kernel32.dll")] public static extern uint EnumSystemFirmwareTables(uint p, byte[] b, uint n);
  [DllImport("kernel32.dll")] public static extern uint GetSystemFirmwareTable(uint p, uint id, byte[] b, uint n);
}
"@
$acpi = 0x41435049
$size = [Fw]::EnumSystemFirmwareTables($acpi, $null, 0)
if ($size -gt 0) {
    $buf = New-Object byte[] $size
    [void][Fw]::EnumSystemFirmwareTables($acpi, $buf, $size)
    $seen = @{}
    for ($o = 0; $o + 4 -le $size; $o += 4) {
        $id = [BitConverter]::ToUInt32($buf, $o)
        if ($seen.ContainsKey($id)) { continue }
        $seen[$id] = 1
        $len = [Fw]::GetSystemFirmwareTable($acpi, $id, $null, 0)
        if ($len -lt 36) { continue }
        $t = New-Object byte[] $len
        [void][Fw]::GetSystemFirmwareTable($acpi, $id, $t, $len)
        $txt = { param($a, $n) ([Text.Encoding]::ASCII.GetString($t, $a, $n) -replace '[^\x20-\x7e]', '').TrimEnd() }
        $sig = & $txt 0 4
        W ""
        W "[acpi $sig]"
        W "signature=$sig"
        W "length=$([BitConverter]::ToUInt32($t, 4))"
        W "revision=$($t[8])"
        W "oem_id=$(& $txt 10 6)"
        W "oem_table_id=$(& $txt 16 8)"
        W ("oem_revision={0:x8}" -f [BitConverter]::ToUInt32($t, 24))
        W "creator_id=$(& $txt 28 4)"
        W ("creator_revision={0:x8}" -f [BitConverter]::ToUInt32($t, 32))
    }
}

# ACPI devices: ACPI\PNP0C09\1 and the like, with their _CIDs and ACPI path
foreach ($d in (Get-PnpDevice -PresentOnly | Where-Object { $_.InstanceId -like 'ACPI\*' })) {
    $hid = ($d.InstanceId -split '\\')[1]
    # newer ids are written ACPI\VEN_INT&DEV_33A1
    if ($hid -match '^VEN_(\w+)&DEV_(\w+)$') { $hid = "$($Matches[1])$($Matches[2])" }
    $cids = @(Prop $d.InstanceId 'DEVPKEY_Device_CompatibleIds' | ForEach-Object { ($_ -replace '^\*', '') -replace '^ACPI\\', '' } | Where-Object { $_ -ne $hid })
    W ""
    W "[acpidev $hid]"
    W "hid=$hid"
    KV cids ($cids -join ' ')
    KV path (Prop $d.InstanceId 'DEVPKEY_Device_BiosDeviceName')
}

$lines | Set-Content -Encoding ASCII $Out
Write-Host "hwprobe: wrote $Out ($(@($lines | Where-Object { $_ -like '[pci *' }).Count) PCI functions, $n USB devices)"
Write-Host "hwprobe: please read the file before you share it"
