#!/bin/bash
# mk_helper_stick.sh: build stick_inst.img, the boot stick of the install helper (the Tahoe 26.7.3 / 25G342 recovery
# BaseSystem in ws_inst.img), from the user's own KDKs, on a Mac. Step 80 (80-install.sh) boots the helper with it.
#   mk_helper_stick.sh OUT.img BOOT_UUID | WS_INST.img
#   BOOT_UUID   the UUID of the helper's role-1 "macOS Base System" APFS volume, which becomes boot-uuid= in xargs.txt.
#               Give the ws_inst.img made by mk_helper_mac.sh (or any helper disk) instead and it is read from there
#               (apfs_uuid.py).
#   inputs : KDK 26B131 (27.2.1: its kernel is the helper's kernel), KDK 25G342 (Tahoe kexts) and KDK 26C5056a
#            (only the kernel, to port the xmark blob back to the 26B131 kernel), all under $KDK_DIR/k_<build>/kdk_files.
#            KDK 26B131 is not pinned in anathema-media: download Kernel_Debug_Kit_27.2.1_build_26B131.dmg
#            (https://github.com/dortania/KdkSupportPkg/releases/tag/26B131, 1251401698 bytes) and run
#            `target/release/anathema-media kdk extract <dmg> $KDK_DIR/k_26B131/kdk_files`.
#   output : OUT.img (200 MiB FAT32 superfloppy: EFI/BOOT/BOOTX64.EFI and anathema/{xkernel,xkc.bin,xcp*.bin,xmark.bin,
#            xargs.txt,xpatch-amd}); the pieces are kept in $WORK/helper_stick/.
# The helper is a Tahoe-era boot, so its loader, xcp blobs, kext roots and kcbuild are not the 27.3 ones in the
# working tree. They are taken from pinned commits (git archive, the working tree is not read for them), see
# LOADER_REV and XMARK_REV below (the xcp blobs are kept in pipeline/helper_xcp); a clone without those commits (a shallow one) is refused.
# What each file is (md5 against the stick the helper was proven on, `ssh debian-lan` ~/m27/stick_inst.img):
#   xkernel      the unmodified 26B131 KDK kernel                                         same
#   xkc.bin      kcbuild: 26B131 kernel, 25G342 then 26B131 Extensions, six entitlement-shim overrides, kc-roots at
#                LOADER_REV + IOSurface, IOAcceleratorFamily2, AppleGPUWrangler, AppleGraphicsDeviceControl, no
#                AnathemaAccel, no HID undefer, no IONDRV timing patch                     same
#   BOOTX64.EFI  anathema-xboot at LOADER_REV                                             same except 14 bytes (PE
#                timestamp, PDB GUID), so its md5 differs on every build
#   xcp,xcp2,xcp3.bin  pipeline/helper_xcp (from commit 93225d5)        same
#   xmark.bin    xmark-273.bin ported back from the 26C5056a to the 26B131 kernel (xmark-port.py), the 27.3-only AMFI
#                entry dropped. The original also has the entry at site 0x102550 (the #GP trampoline hook of __HIB,
#                documented in xmark-drop.py as the cause of a user #GP hang on 27.3 and not needed here)   33 of its 34 entries
#   xklog.bin    not made: the loader does not read it (the stick it was proven on carries a copy)
#   xargs.txt, xpatch-amd   the same text as the original
# Rerunnable: every product is rebuilt.
set -euo pipefail
. "$(dirname "$0")/config.sh"

OUT=${1:-}; ARG2=${2:-}
[ -n "$OUT" ] && [ -n "$ARG2" ] || die "usage: mk_helper_stick.sh OUT.img BOOT_UUID | WS_INST.img"

LOADER_REV=b566604   # the Tahoe-era loader (reproduces the helper stick's BOOTX64.EFI), plus tools/kcbuild.py and tools/kc-roots.txt
XMARK_REV=5008b4c    # tools/m27/debian/xmark-273.bin (the 27.3 blob that is ported back below)
S=$WORK/helper_stick
KDKH=$KDK_DIR/k_26B131/kdk_files/System/Library
KDKT=$KDK_DIR/k_25G342/kdk_files/System/Library
KDK273=$KDK_DIR/k_26C5056a/kdk_files/System/Library
IMG_BYTES=209715200

declare -a NAMES=(xkernel xkc.bin BOOTX64.EFI xcp.bin xcp2.bin xcp3.bin xmark.bin xargs.txt xpatch-amd)
known() { case $1 in
  xkernel) echo 33da3da2aefce3360ce481d6e2278fa6;;
  xkc.bin) echo 8bd317db5649ada96091cc70da680093;;
  BOOTX64.EFI) echo 968cfe8a25c7;;  # prefix only: the PE timestamp and PDB GUID differ per build
  xcp.bin) echo e5843931eada43f8087704ded8a1d2e5;;
  xcp2.bin) echo 5bda4cb34cae90f622a0dbc8b524accf;;
  xcp3.bin) echo 668da179cac0c07414ee337b48e85e31;;
  xmark.bin) echo 6eb5315f9209af402078e8b44a395cda;;
  xargs.txt|xpatch-amd) echo -;;
esac; }

# ---- preflight
case "$OUT" in /*) ;; *) OUT=$PWD/$OUT;; esac
for d in "$KDKH/Kernels/kernel" "$KDKH/Extensions" "$KDKT/Extensions" "$KDK273/Kernels/kernel"; do
  [ -e "$d" ] || die "missing $d: the helper stick needs the KDKs 26B131, 25G342 and 26C5056a under $KDK_DIR (k_<build>/kdk_files); 26B131 is not pinned in anathema-media, see the header of this script"
done
for f in "$REPO/tools/m27/debian/xmark-port.py" "$P/gen_kext_overrides.py" "$P/apfs_uuid.py"; do [ -f "$f" ] || die "missing repo file $f"; done
command -v xcrun >/dev/null || die "xcode command line tools needed (hdiutil, cargo toolchain)"
case " $(cd "$REPO" && rustup target list --installed 2>/dev/null | tr '\n' ' ') " in *" x86_64-unknown-uefi "*) ;; *) die "rust target missing: rustup target add x86_64-unknown-uefi";; esac
for r in $LOADER_REV $XMARK_REV; do
  git -C "$REPO" cat-file -e "$r^{commit}" 2>/dev/null || die "commit $r is not in this clone (a shallow clone? git fetch --unshallow)"
done
if [ -f "$ARG2" ]; then
  BOOT_UUID=$(python3 -I "$P/apfs_uuid.py" "$ARG2") || die "could not read the volume UUID of $ARG2"
else
  BOOT_UUID=$ARG2
fi
case "$BOOT_UUID" in
  [0-9A-F][0-9A-F][0-9A-F][0-9A-F][0-9A-F][0-9A-F][0-9A-F][0-9A-F]-[0-9A-F][0-9A-F][0-9A-F][0-9A-F]-[0-9A-F][0-9A-F][0-9A-F][0-9A-F]-[0-9A-F][0-9A-F][0-9A-F][0-9A-F]-[0-9A-F][0-9A-F][0-9A-F][0-9A-F][0-9A-F][0-9A-F][0-9A-F][0-9A-F][0-9A-F][0-9A-F][0-9A-F][0-9A-F]) ;;
  *) die "BOOT_UUID '$BOOT_UUID' is not an upper-case UUID, and no such file";;
esac
log "boot-uuid $BOOT_UUID"
rm -rf "$S"; mkdir -p "$S"

# ---- the pinned sources
log "pinned sources ($LOADER_REV, $XMARK_REV)"
mkdir -p "$S/src" "$S/assets"
git -C "$REPO" archive "$LOADER_REV" Cargo.toml Cargo.lock rust-toolchain.toml crates tools/kcbuild.py tools/kc-roots.txt | tar -x -C "$S/src"
for f in xcp.bin xcp2.bin xcp3.bin; do
  cp "$P/helper_xcp/$f" "$S/assets/$f" || die "missing $P/helper_xcp/$f"
done
git -C "$REPO" show "$XMARK_REV:tools/m27/debian/xmark-273.bin" >"$S/assets/xmark-273.bin" || die "xmark-273.bin is not in commit $XMARK_REV"

# ---- 1. xkernel: the 26B131 kernel as it is
log "xkernel"
cp "$KDKH/Kernels/kernel" "$S/xkernel"

# ---- 2. kext overrides (copyClientEntitlement import renamed). lifs from 26B131, the rest and the two GPU bundles from 25G342
log "kext overrides"
python3 -I "$P/gen_kext_overrides.py" "$S/ovr_a" "$KDKH/Extensions" "$KDKT/Extensions" >/dev/null
python3 -I "$P/gen_kext_overrides.py" "$S/ovr_b" "$KDKT/Extensions" "$KDKT/Extensions" >/dev/null
O=$S/ext_ovr; mkdir -p "$O"
for k in lifs CoreAnalyticsFamily IOHIDFamily IOGraphicsFamily; do cp -R "$S/ovr_a/$k.kext" "$O/"; done
for k in AppleGPUWrangler AppleGraphicsDeviceControl; do cp -R "$S/ovr_b/$k.kext" "$O/"; done

# ---- 3. kext collection
log "kcbuild"
ROOTS=$(tr '\n' ' ' <"$S/src/tools/kc-roots.txt")
python3 "$S/src/tools/kcbuild.py" --kernel "$KDKH/Kernels/kernel" \
  --ext "$KDKT/Extensions" --ext "$KDKH/Extensions" \
  --prefer-last com.apple.kec.corecrypto --prefer-last com.apple.kec.Compression --prefer-last com.apple.kec.pthread --prefer-last com.apple.kec.Libm \
  --prefer-last com.apple.kec.AppleEncryptedArchive --prefer-last com.apple.kec.XrtHostedXnu --prefer-last com.apple.security.AppleImage4 \
  --override com.apple.filesystems.lifs="$O/lifs.kext" --override com.apple.iokit.CoreAnalyticsFamily="$O/CoreAnalyticsFamily.kext" \
  --override com.apple.iokit.IOHIDFamily="$O/IOHIDFamily.kext" --override com.apple.iokit.IOGraphicsFamily="$O/IOGraphicsFamily.kext" \
  --override com.apple.AppleGPUWrangler="$O/AppleGPUWrangler.kext" --override com.apple.AppleGraphicsDeviceControl="$O/AppleGraphicsDeviceControl.kext" \
  --strip com.apple.security.AppleImage4:AppleSecurityExtension --strip com.apple.kext.CoreTrust:AppleSecurityExtension \
  --codeless com.apple.driver.AppleMobileFileIntegrity --base 0xffffff8002000000 --out "$S/xkc.bin" \
  $ROOTS com.apple.iokit.IOSurface com.apple.iokit.IOAcceleratorFamily2 com.apple.AppleGPUWrangler com.apple.AppleGraphicsDeviceControl \
  >"$S/kcbuild.log" 2>&1 || { tail -20 "$S/kcbuild.log" >&2; die "kcbuild failed (log: $S/kcbuild.log)"; }

# ---- 4. UEFI loader
log "anathema-xboot loader at $LOADER_REV"
(cd "$S/src" && CARGO_TARGET_DIR="$S/target" cargo build --release --target x86_64-unknown-uefi -p anathema-xboot) >"$S/loader_build.log" 2>&1 \
  || { tail -20 "$S/loader_build.log" >&2; die "loader build failed (log: $S/loader_build.log)"; }
cp "$S/target/x86_64-unknown-uefi/release/anathema-xboot.efi" "$S/BOOTX64.EFI"

# ---- 5. xmark: the 27.3 blob ported back to the 26B131 kernel (its AMFI entry has no 26B131 counterpart)
log "xmark"
python3 -I "$REPO/tools/m27/debian/xmark-port.py" "$KDK273/Kernels/kernel" "$KDKH/Kernels/kernel" "$S/assets/xmark-273.bin" "$S/xmark.bin" --drop ac4b4a >"$S/xmark.log" 2>&1 \
  || { tail -20 "$S/xmark.log" >&2; die "xmark-port failed (log: $S/xmark.log)"; }

# ---- 6. straight copies and small files
cp "$S/assets/xcp.bin" "$S/assets/xcp2.bin" "$S/assets/xcp3.bin" "$S/"
printf '%s' "-v keepsyms=1 debug=0x14e npci=0x3000 dart=0 cpus=1 kt_fixed_zones=200 kt_var_heaps=6 rd=uuid boot-uuid=${BOOT_UUID} ipc_control_port_options=0 serial=3 anxlog=1 dk=0x8001" >"$S/xargs.txt"
printf '1' >"$S/xpatch-amd"

# ---- 7. the stick image: 200 MiB FAT32 superfloppy
log "stick image"
rm -f "$S/stick.dmg"
hdiutil create -quiet -size 200m -fs "MS-DOS FAT32" -volname ESP -layout NONE "$S/stick.dmg" >/dev/null
MNT=$(hdiutil attach -nobrowse "$S/stick.dmg" 2>/dev/null | awk '/\/Volumes\//{sub(/^.*\/Volumes/,"/Volumes"); print; exit}')
[ -n "$MNT" ] || die "hdiutil attach failed"
detach() { [ -n "${MNT:-}" ] && hdiutil detach -quiet "$MNT" 2>/dev/null || true; MNT=; }
trap detach EXIT
mkdir -p "$MNT/EFI/BOOT" "$MNT/anathema"
cp "$S/BOOTX64.EFI" "$MNT/EFI/BOOT/BOOTX64.EFI"
for f in xkernel xkc.bin xcp.bin xcp2.bin xcp3.bin xmark.bin xargs.txt xpatch-amd; do cp "$S/$f" "$MNT/anathema/$f"; done
sync
bad=0
cmp -s "$S/BOOTX64.EFI" "$MNT/EFI/BOOT/BOOTX64.EFI" || bad=1
for f in "${NAMES[@]}"; do [ "$f" = BOOTX64.EFI ] || cmp -s "$S/$f" "$MNT/anathema/$f" || bad=1; done
detach; trap - EXIT
mv "$S/stick.dmg" "$S/stick.img"
[ "$bad" = 0 ] || die "stick.img contents differ from the inputs"
[ "$(stat -f %z "$S/stick.img")" = "$IMG_BYTES" ] || die "stick.img is $(stat -f %z "$S/stick.img") bytes, expected $IMG_BYTES"
head -c 128 "$S/stick.img" | strings | grep -q FAT32 || log "warning: stick.img does not look FAT32"
mkdir -p "$(dirname "$OUT")"
cp "$S/stick.img" "$OUT"

# ---- 8. summary
echo
printf '%-14s %-34s %-34s %s\n' file md5 original result
for f in "${NAMES[@]}"; do
  m=$(md5 -q "$S/$f"); k=$(known "$f")
  if [ "$k" = - ]; then r=n/a
  elif [ "${m#"$k"}" != "$m" ] || [ "$m" = "$k" ]; then r=same
  else r=differs; fi
  printf '%-14s %-34s %-34s %s\n' "$f" "$m" "$k" "$r"
done
echo "(BOOTX64.EFI: 14 bytes of PE timestamp and PDB GUID differ on every build; xmark.bin: one entry fewer, see the header)"
echo "helper stick: $OUT ($IMG_BYTES bytes), boot-uuid $BOOT_UUID"
