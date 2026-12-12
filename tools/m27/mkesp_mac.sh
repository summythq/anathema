#!/bin/bash
# build a FAT superfloppy ESP image of an anathema-xboot stick on macOS (hdiutil, no mtools needed), for tools/qemu/xrun_esp.sh
# usage: mkesp_mac.sh OUT.img LOADER.efi KERNEL XKC XCP XCP2 XCP3 XMARK [XARGS_FILE]
#   LOADER.efi  target/x86_64-unknown-uefi/release/anathema-xboot.efi  -> /EFI/BOOT/BOOTX64.EFI
#   KERNEL      the kernel Mach-O (the KDK System/Library/Kernels/kernel is byte-identical to the stick's xkernel)
#   XKC         the kext collection from kcbuild.py (an empty file boots, but the kernel then panics in
#               generatePlatformUUID: g_crypto_funcs is only set once the corecrypto kext has started)
#   XCP*, XMARK crates/anathema-setup/assets/xcp*.bin and tools/m27/debian/xmark-273.bin
#   XARGS_FILE  optional, becomes /anathema/xargs.txt (e.g. add anxcsrint=1)
# 27.3 smoke test: mkesp_mac.sh /tmp/s.img ... && WAIT=150 tools/qemu/xrun_esp.sh /tmp/s.img   (QCPU=EPYC-Rome for the AMD patch set)
set -e
OUT=$1; shift
rm -f "$OUT" "$OUT.dmg"
hdiutil create -quiet -size 96m -fs MS-DOS -volname ESP -layout NONE "$OUT.dmg" >/dev/null
MNT=$(hdiutil attach -nobrowse "$OUT.dmg" 2>/dev/null | awk '/\/Volumes\//{sub(/^.*\/Volumes/,"/Volumes"); print; exit}')
mkdir -p "$MNT/EFI/BOOT" "$MNT/anathema"
cp "$1" "$MNT/EFI/BOOT/BOOTX64.EFI"
cp "$2" "$MNT/anathema/xkernel"; cp "$3" "$MNT/anathema/xkc.bin"
cp "$4" "$MNT/anathema/xcp.bin"; cp "$5" "$MNT/anathema/xcp2.bin"; cp "$6" "$MNT/anathema/xcp3.bin"; cp "$7" "$MNT/anathema/xmark.bin"
[ -n "$8" ] && cp "$8" "$MNT/anathema/xargs.txt"
sync; hdiutil detach -quiet "$MNT"
mv "$OUT.dmg" "$OUT"
echo "made $OUT"
