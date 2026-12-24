#!/bin/sh
# Hardware inventory for Anathema's driver coverage check (docs/driver-coverage.md).
#
# Run it from a Linux live USB on the PC you want to test, as root if you can (the ACPI table headers need it):
#
#   sudo sh hwprobe.sh            writes ./hwprobe.txt
#   sudo sh hwprobe.sh FILE       writes FILE
#
# It only reads /sys, /proc and the output of lspci and lsusb. It uses no network. It writes no serial numbers,
# UUIDs, asset tags or network (MAC) addresses: those files are never read, and lines of tool output that could hold
# one are dropped. Look at the file before you share it.
#
# The format (one "[kind id]" section per thing, "key=value" lines) is the one the loader writes to
# \anathema\hwdump.txt when \anathema\xhwdump exists, so `anathema-drvcov` reads either.
set -u
LC_ALL=C
export LC_ALL
OUT=${1:-hwprobe.txt}

# one line of printable text, at most 80 characters. Lenovo's cameras carry their "8S" part code, serial number
# included, as the USB manufacturer: it is left out
one() { tr -d '\r' | head -n 1 | tr -c '[:print:]' ' ' | sed 's/8S[0-9A-Z]\{18,\}/(part code)/g' | cut -c1-80 | sed 's/^ *//; s/ *$//'; }
rd() { [ -r "$1" ] && one <"$1"; }
# a hex sysfs value without its 0x
hx() { [ -r "$1" ] && one <"$1" | sed 's/^0x//'; }
kv() { [ -n "$2" ] && printf '%s=%s\n' "$1" "$2"; return 0; }
# bus:dev.fn of the PCI device a sysfs path sits under (the last one on the path)
pci_of() { readlink -f "$1" 2>/dev/null | tr '/' '\n' | grep -E '^[0-9a-f]{4}:[0-9a-f]{2}:[0-9a-f]{2}\.[0-7]$' | tail -n 1; }
# drop anything that looks like a serial number or a MAC address from tool output
scrub() { grep -v -i -E 'serial|uuid|asset' | sed -E 's/([0-9A-Fa-f]{2}[:-]){5}[0-9A-Fa-f]{2}/xx:xx:xx:xx:xx:xx/g'; }

{
echo "# anathema hwprobe 1"
echo "# source: linux"
echo "# no serial numbers, UUIDs or network addresses are collected"
[ "$(id -u)" = 0 ] || echo "# note: not run as root: no ACPI table headers"
echo "# note: kernel $(uname -r | one)"

echo
echo "[system]"
echo "source=linux"
kv cpu "$(grep -m1 '^model name' /proc/cpuinfo 2>/dev/null | sed 's/^[^:]*: *//' | one)"
kv cpus "$(grep -c '^processor' /proc/cpuinfo 2>/dev/null)"
kv memory_kib "$(awk '/^MemTotal:/ {print $2}' /proc/meminfo 2>/dev/null)"
D=/sys/class/dmi/id
for f in sys_vendor product_name product_version product_sku product_family board_vendor board_name board_version \
	bios_vendor bios_version bios_date chassis_type; do
	kv "$f" "$(rd "$D/$f")"
done
[ -d /sys/firmware/efi ] && echo "firmware=uefi" || echo "firmware=bios"

for p in /sys/bus/pci/devices/*; do
	[ -e "$p/vendor" ] || continue
	echo
	echo "[pci $(basename "$p")]"
	kv vendor "$(hx "$p/vendor")"
	kv device "$(hx "$p/device")"
	kv subsystem_vendor "$(hx "$p/subsystem_vendor")"
	kv subsystem_device "$(hx "$p/subsystem_device")"
	kv class "$(hx "$p/class")"
	kv revision "$(hx "$p/revision")"
	kv header_type "$(od -An -tx1 -j14 -N1 "$p/config" 2>/dev/null | tr -d ' \n')"
	kv acpi_path "$(rd "$p/firmware_node/path")"
	[ -e "$p/driver" ] && kv driver "$(basename "$(readlink "$p/driver")")"
done

# usb controllers: Linux splits an xHCI into a USB 2 and a USB 3 root hub, each with its own port numbers
for c in $(for r in /sys/bus/usb/devices/usb*; do [ -e "$r" ] && pci_of "$r"; done | sort -u); do
	cls=$(hx "/sys/bus/pci/devices/$c/class")
	case $cls in
	0c0300) kind=uhci ;; 0c0310) kind=ohci ;; 0c0320) kind=ehci ;; 0c0330) kind=xhci ;; 0c0340) kind=usb4 ;; *) kind=other ;;
	esac
	total=0
	hubs=""
	for r in /sys/bus/usb/devices/usb*; do
		[ "$(pci_of "$r")" = "$c" ] || continue
		n=$(rd "$r/maxchild")
		total=$((total + ${n:-0}))
		hubs="$hubs $(basename "$r"):usb$(rd "$r/version" | cut -d. -f1):${n:-0}"
	done
	echo
	echo "[usbhc $c]"
	echo "kind=$kind"
	echo "ports=$total"
	echo "roothubs=${hubs# }"
done

for u in /sys/bus/usb/devices/*; do
	n=$(basename "$u")
	case $n in usb*|*:*) continue ;; esac
	[ -r "$u/idVendor" ] || continue
	echo
	echo "[usb $n]"
	kv controller "$(pci_of "$u")"
	kv port "$(rd "$u/devpath")"
	kv vendor "$(rd "$u/idVendor")"
	kv product "$(rd "$u/idProduct")"
	kv bcd_device "$(rd "$u/bcdDevice")"
	kv bcd_usb "$(rd "$u/version" | awk -F. '{printf "%02d%02d", $1, $2}')"
	kv class "$(rd "$u/bDeviceClass")"
	kv subclass "$(rd "$u/bDeviceSubClass")"
	kv protocol "$(rd "$u/bDeviceProtocol")"
	kv speed "$(rd "$u/speed")"
	kv manufacturer "$(rd "$u/manufacturer")"
	kv product_name "$(rd "$u/product")"
	ifs=""
	drv=""
	for i in "$u/$n":*; do
		[ -r "$i/bInterfaceClass" ] || continue
		num=$((0x$(rd "$i/bInterfaceNumber")))
		ifs="$ifs $num:$(rd "$i/bInterfaceClass")/$(rd "$i/bInterfaceSubClass")/$(rd "$i/bInterfaceProtocol")"
		[ -e "$i/driver" ] && drv="$drv $num:$(basename "$(readlink "$i/driver")")"
	done
	kv interfaces "${ifs# }"
	kv drivers "${drv# }"
done

# HD Audio codecs: lspci shows only the controller, macOS drivers match the codec
for h in /sys/class/sound/hwC*D*; do
	[ -r "$h/vendor_id" ] || continue
	echo
	echo "[hda $(basename "$h")]"
	kv controller "$(pci_of "$h")"
	kv vendor_id "$(hx "$h/vendor_id")"
	kv subsystem_id "$(hx "$h/subsystem_id")"
	kv revision_id "$(hx "$h/revision_id")"
	kv name "$(rd "$h/chip_name")"
done

# ACPI table headers (signature, OEM ids, revisions), not the tables
for t in /sys/firmware/acpi/tables/*; do
	[ -f "$t" ] && [ -r "$t" ] || continue
	sig=$(dd if="$t" bs=1 count=4 2>/dev/null | tr -cd '[:print:]')
	[ -n "$sig" ] || continue
	s() { dd if="$t" bs=1 skip="$1" count="$2" 2>/dev/null | tr -d '\000' | tr -cd '[:print:]' | sed 's/ *$//'; }
	u() { od -An -tu4 -j "$1" -N4 "$t" 2>/dev/null | tr -d ' \n'; }
	echo
	echo "[acpi $(basename "$t")]"
	echo "signature=$sig"
	kv length "$(u 4)"
	kv revision "$(od -An -tu1 -j8 -N1 "$t" 2>/dev/null | tr -d ' \n')"
	echo "oem_id=$(s 10 6)"
	echo "oem_table_id=$(s 16 8)"
	printf 'oem_revision=%08x\n' "$(u 24)"
	echo "creator_id=$(s 28 4)"
	printf 'creator_revision=%08x\n' "$(u 32)"
done

# ACPI devices: macOS drivers for ECs, batteries, I2C and PS/2 match their _HID and _CID
for a in /sys/bus/acpi/devices/*; do
	[ -r "$a/hid" ] || continue
	st=$(rd "$a/status")
	[ "${st:-15}" = 0 ] && continue
	echo
	echo "[acpidev $(basename "$a")]"
	kv hid "$(rd "$a/hid")"
	kv cids "$(rd "$a/modalias" | sed 's/^acpi://; s/:$//' | tr ':' '\n' | sed 1d | tr '\n' ' ' | sed 's/ *$//')"
	kv path "$(rd "$a/path")"
	kv status "$st"
done

# the tools' own view, for people reading the file
raw() {
	command -v "$1" >/dev/null 2>&1 || return 0
	echo
	echo "[raw $*]"
	"$@" 2>/dev/null | scrub | sed 's/^/| /'
}
raw lspci -nnvk
raw lsusb
raw lsusb -t
} >"$OUT"

echo "hwprobe: wrote $OUT ($(grep -c '^\[pci ' "$OUT") PCI functions, $(grep -c '^\[usb ' "$OUT") USB devices, $(grep -c '^\[acpi ' "$OUT") ACPI tables)"
[ "$(id -u)" = 0 ] || echo "hwprobe: run it as root (sudo sh $0) to include the ACPI table headers"
echo "hwprobe: please read the file before you share it"
