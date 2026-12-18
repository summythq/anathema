#!/bin/sh
# Tests esp_foreign from agent/install-to-disk.sh on synthetic FAT directory entries. No disk is read.
cd "$(dirname "$0")" || exit 1
eval "$(sed -n '/^esp_foreign() {/,/^}/p' agent/install-to-disk.sh)"
# the marker the check looks for must still be in the loader
grep -q 'com1("anathema-xboot: ' ../../../../crates/anathema-xboot/src/main.rs || { echo "FAIL loader marker gone"; exit 1; }
t=$(mktemp) || exit 1
rc=0
# check <name> <expected output> <printf format of the image>
check() {
  printf "$3" >"$t"
  got=$(esp_foreign "$t")
  [ "${got% }" = "$2" ] || { echo "FAIL $1: got '$got', wanted '$2'"; rc=1; }
}
check "empty ESP" "" '\000\000\000\000'
check "ours" "" 'BOOTX64 EFI\040\000\000anathema-xboot: kext block installed\000'
check "other fallback loader" "EFI/BOOT/BOOTX64.EFI" 'BOOTX64 EFI\040\000\000GRUB\000'
check "other fallback loader, no attributes" "EFI/BOOT/BOOTX64.EFI" 'BOOTX64 EFI\000\000some loader\000'
check "deleted entry" "" '\345OOTX64 EFI\040\000'
check "Windows folder" "MICROS~1" 'MICROS~1   \020\000'
check "Ubuntu folder next to ours" "UBUNTU" 'UBUNTU     \020\000BOOTX64 EFI\040anathema-xboot: x\000'
check "a word inside a file" "" 'see UBUNTU for details\000'
esp_foreign /nonexistent >/dev/null; [ $? = 2 ] || { echo "FAIL unreadable image"; rc=1; }
rm -f "$t"
[ $rc = 0 ] && echo "esp check ok"
exit $rc
