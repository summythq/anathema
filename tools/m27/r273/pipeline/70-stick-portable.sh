#!/bin/bash
# 70-stick-portable.sh: build the boot stick (a 200 MiB FAT32 ESP image) for the 27.3 target on Linux (or macOS), with
# no Apple tools: GNU md5sum/stat-free, mkfs.vfat + mtools for the image (no root, no loop mount, as usb/make_stick.sh).
#   usage: 70-stick-portable.sh                  build everything
#          70-stick-portable.sh --set-uuid [UUID]  after step 80: set boot-uuid in the finished stick image
#   inputs : KDK 26C5056a + KDK 25G342 under $KDK_DIR (a path; where they come from is not this script's business),
#            a PREBUILT AnathemaAccel.kext (ACCEL_KEXT=path to the .kext dir or a .tar.gz from
#            kext/AnathemaAccel/package_prebuilt.sh; default $WORK/prebuilt/AnathemaAccel.kext[.tar.gz]),
#            the loader: LOADER_EFI=path or $WORK/prebuilt/BOOTX64.EFI, else built with cargo (needs the
#            x86_64-unknown-uefi rust target),
#            $WORK/target_uuid if it exists (else a placeholder: the stick is not bootable until --set-uuid)
#   outputs: $WORK/stick/{xkernel,xkc.bin,BOOTX64.EFI,xcp*.bin,xmark.bin,xargs.txt,xpatch-amd,stick.img}
# Needs: python3 mkfs.vfat mmd mcopy mdir md5sum (+ cargo when no prebuilt loader). DEB=local: DEBDIR is a local path.
set -euo pipefail
. "$(dirname "$0")/config.sh"
export PATH=$PATH:/usr/sbin:/sbin
export MTOOLS_SKIP_CHECK=1

S=$WORK/stick
KDK273=$KDK_DIR/k_26C5056a/kdk_files/System/Library
KDKT=$KDK_DIR/k_25G342/kdk_files/System/Library
ASSETS=$REPO/crates/anathema-setup/assets
IMG_BYTES=209715200
PLACEHOLDER_UUID=00000000-0000-0000-0000-000000000000
UUID_RE='^[0-9A-Fa-f]{8}-[0-9A-Fa-f]{4}-[0-9A-Fa-f]{4}-[0-9A-Fa-f]{4}-[0-9A-Fa-f]{12}$'

md5f() { if command -v md5sum >/dev/null; then md5sum <"$1" | cut -d' ' -f1; else md5 -q "$1"; fi; }
sizef() { wc -c <"$1" | tr -d ' '; }
rsh() { if [ "$DEB" = local ]; then bash -c "$*"; else ssh "$DEB" "$*"; fi; }
need() { for t in "$@"; do command -v "$t" >/dev/null || die "missing tool: $t"; done; }

# ---------------------------------------------------------------------------------------------------------------
# --set-uuid: boot-uuid for the installed target. The guest prints "M27_TARGET_UUID=<uuid>" (guest/prep_target.sh)
# and inst.sh ends with "inst: UUID <uuid>"; both are in the serial log $DEBDIR/$NAME-inst.log on the QEMU host (or in
# the file INST_LOG). Either one is used; when both are present they must agree. The result goes to
# $WORK/target_uuid and into anathema/xargs.txt inside $S/stick.img (mtools, in place).
if [ "${1:-}" = --set-uuid ]; then
  need mcopy md5sum
  [ -f "$S/stick.img" ] || die "no $S/stick.img: run $0 first"
  U=${2:-}
  if [ -z "$U" ]; then
    if [ -n "${INST_LOG:-}" ]; then LOGTXT=$(tr -d '\r' <"$INST_LOG")
    else LOGTXT=$(rsh "cat $DEBDIR/$NAME-inst.log" | tr -d '\r'); fi
    A=$(printf '%s\n' "$LOGTXT" | grep -a '^M27_TARGET_UUID=' | tail -n1 | sed 's/^M27_TARGET_UUID=//' | tr -d ' ' || true)
    B=$(printf '%s\n' "$LOGTXT" | grep -a '^inst: UUID ' | tail -n1 | sed 's/^inst: UUID //' | tr -d ' ' || true)
    [ -n "$A$B" ] || die "no M27_TARGET_UUID= or 'inst: UUID' line in the install log (did step 80 run?)"
    for x in "$A" "$B"; do [ -z "$x" ] || [[ $x =~ $UUID_RE ]] || die "bad uuid in the install log: '$x'"; done
    if [ -n "$A" ] && [ -n "$B" ] && [ "$(echo "$A" | tr a-f A-F)" != "$(echo "$B" | tr a-f A-F)" ]; then
      die "install log disagrees: prep_target.sh made $A but the finished install reports $B"
    fi
    U=${B:-$A}
  fi
  [[ $U =~ $UUID_RE ]] || die "uuid must look like 11111111-2222-3333-4444-555555555555 (got '$U')"
  U=$(echo "$U" | tr a-f A-F)
  [ "$U" != "$(echo "$PLACEHOLDER_UUID")" ] || die "refusing the all-zero placeholder uuid"
  IMG=$S/stick.img
  CUR=$(mcopy -n -i "$IMG" ::/anathema/xargs.txt -)
  case $CUR in *boot-uuid=*) NEW=$(printf '%s' "$CUR" | sed -E "s/boot-uuid=[^ ]*/boot-uuid=$U/");; *) NEW="$CUR boot-uuid=$U";; esac
  T=$(mktemp); trap 'rm -f "$T"' EXIT
  printf '%s' "$NEW" >"$T"                       # no trailing newline, like the original stick
  mcopy -o -i "$IMG" "$T" ::/anathema/xargs.txt
  [ "$(mcopy -n -i "$IMG" ::/anathema/xargs.txt - | md5f /dev/stdin)" = "$(md5f "$T")" ] || die "xargs.txt read-back mismatch"
  printf '%s' "$NEW" >"$S/xargs.txt"
  echo "$U" >"$WORK/target_uuid"
  log "boot-uuid set to $U ($WORK/target_uuid and anathema/xargs.txt in $IMG)"
  echo "xargs.txt: $NEW"
  exit 0
fi

# known-good md5s (the stick the 27.3 bring-up was proven on); a DIFF is reported, not fatal, except where noted
declare -a NAMES=(xkernel xkc.bin BOOTX64.EFI xcp.bin xcp2.bin xcp3.bin xmark.bin xargs.txt xpatch-amd)
known() { case $1 in
  xkernel) echo 745f8bbc5d969b69ed8cb70c97e43586;;
  xkc.bin) echo 856626d94bbe7444ae3cccf20f7eacee;;
  BOOTX64.EFI) echo 4f9305f418b3b60cbb9d851f6eee52f8;;
  xcp.bin) echo f84a6b1e5cd9702c382372dfa2d9f0c5;;
  xcp2.bin) echo 33b03441e16d85115b3c9faf0ae38020;;
  xcp3.bin) echo 19d82e78b8fbdf1abd4e518462b0ac1d;;
  xmark.bin) echo 4037bf40328407837cffc0dec2fad0c8;;  # the bring-up stick's fa41b845... with CPUID HTT kept (one byte, see xmark-port.py --keep-htt)
  xargs.txt) echo -;;
  xpatch-amd) echo -;;
esac; }

# ---- preflight
need python3 mkfs.vfat mmd mcopy mdir
command -v md5sum >/dev/null || command -v md5 >/dev/null || die "missing tool: md5sum"
for d in "$KDK273/Kernels/kernel" "$KDK273/Extensions" "$KDKT/Extensions"; do
  [ -e "$d" ] || die "missing $d: put KDK 26C5056a and 25G342 under $KDK_DIR (k_26C5056a/kdk_files, k_25G342/kdk_files)"
done
if [ -f "$WORK/target_uuid" ]; then
  BOOT_UUID=$(head -n1 "$WORK/target_uuid" | tr -d '[:space:]')
  [[ $BOOT_UUID =~ $UUID_RE ]] || die "$WORK/target_uuid does not hold a uuid: '$BOOT_UUID'"
else
  BOOT_UUID=$PLACEHOLDER_UUID
  log "no $WORK/target_uuid yet: boot-uuid is a placeholder, run '$0 --set-uuid' after step 80"
fi
for f in "$REPO/tools/kcbuild.py" "$REPO/tools/kc-roots.txt" "$M27T/kpatch_csvalid.py" "$M27T/debian/xmark-273.bin" \
         "$ASSETS/xcp.bin" "$ASSETS/xcp2.bin" "$ASSETS/xcp3.bin"; do [ -f "$f" ] || die "missing repo file $f"; done

# AnathemaAccel: prebuilt (our own code, built on a Mac by kext/AnathemaAccel/package_prebuilt.sh); on macOS with Xcode it can still be built
ACCEL_SRC=${ACCEL_KEXT:-}
if [ -z "$ACCEL_SRC" ]; then
  for c in "$WORK/prebuilt/AnathemaAccel.kext" "$WORK/prebuilt/AnathemaAccel.kext.tar.gz"; do [ -e "$c" ] && { ACCEL_SRC=$c; break; }; done
fi
if [ -z "$ACCEL_SRC" ]; then
  if [ "$(uname)" = Darwin ] && command -v xcrun >/dev/null; then ACCEL_SRC=BUILD
  else die "no prebuilt AnathemaAccel.kext: set ACCEL_KEXT=path (kext dir or .tar.gz from kext/AnathemaAccel/package_prebuilt.sh) or put it in $WORK/prebuilt/"; fi
elif [ ! -e "$ACCEL_SRC" ]; then die "ACCEL_KEXT $ACCEL_SRC does not exist"; fi

# the loader: prebuilt EFI or cargo
LOADER=${LOADER_EFI:-}
[ -n "$LOADER" ] || { [ -f "$WORK/prebuilt/BOOTX64.EFI" ] && LOADER=$WORK/prebuilt/BOOTX64.EFI; } || true
if [ -n "$LOADER" ]; then [ -f "$LOADER" ] || die "loader $LOADER does not exist"
else
  need cargo
  if command -v rustup >/dev/null; then (cd "$REPO" && rustup target list --installed 2>/dev/null | grep -qx x86_64-unknown-uefi) || die "rust target missing: rustup target add x86_64-unknown-uefi"
  else [ -d "$(rustc --print sysroot 2>/dev/null)/lib/rustlib/x86_64-unknown-uefi" ] || die "no x86_64-unknown-uefi rust target (install rustup, or pass LOADER_EFI=prebuilt BOOTX64.EFI)"; fi
fi
mkdir -p "$S"

# ---- 1. xkernel: the 27.3 kernel with the CoreTrust/csvalid patch
log "xkernel"
python3 "$M27T/kpatch_csvalid.py" "$KDK273/Kernels/kernel" "$S/xkernel" >/dev/null

# ---- 2. kext overrides (copyClientEntitlement import renamed)
log "kext overrides"
rm -rf "$S/ext_ovr"
python3 -I "$P/gen_kext_overrides.py" "$S/ext_ovr" "$KDK273/Extensions" "$KDKT/Extensions" >/dev/null
python3 -I "$P/gen_ahci_override.py" "$S/ext_ovr/AppleAHCIPort.kext" "$KDKT/Extensions/AppleAHCIPort.kext" >/dev/null

# ---- 3. AnathemaAccel: the prebuilt kext goes into $S/ext_ana (checked: Info.plist, a Mach-O kext binary, our bundle id)
log "AnathemaAccel ($ACCEL_SRC)"
rm -rf "$S/accel_src" "$S/ext_ana"; mkdir -p "$S/ext_ana"
if [ "$ACCEL_SRC" = BUILD ]; then
  cp -R "$M27T/kext/AnathemaAccel" "$S/accel_src"
  (cd "$S/accel_src" && bash ./build.sh) >"$S/accel_build.log" 2>&1 || { tail -20 "$S/accel_build.log" >&2; die "AnathemaAccel build failed (log: $S/accel_build.log)"; }
  cp -R "$S/accel_src/AnathemaAccel.kext" "$S/ext_ana/"
elif [ -d "$ACCEL_SRC" ]; then cp -R "$ACCEL_SRC" "$S/ext_ana/AnathemaAccel.kext"
else tar -xzf "$ACCEL_SRC" -C "$S/ext_ana"; fi
K=$S/ext_ana/AnathemaAccel.kext/Contents
[ -f "$K/Info.plist" ] && [ -f "$K/MacOS/AnathemaAccel" ] || die "AnathemaAccel.kext is not a kext bundle (need Contents/Info.plist and Contents/MacOS/AnathemaAccel)"
[ "$(head -c4 "$K/MacOS/AnathemaAccel" | od -An -tx1 | tr -d ' \n')" = cffaedfe ] || die "AnathemaAccel binary is not an x86_64 Mach-O"
grep -aq net.summyt.anathema.accel "$K/Info.plist" || die "Info.plist is not net.summyt.anathema.accel"
# AnathemaUSBMap (the loader's USB port map, see kext/AnathemaUSBMap): USBMAP_KEXT=prebuilt .kext dir, else
# $WORK/prebuilt/AnathemaUSBMap.kext, else built on macOS; without it the stick works with Apple's first-15-ports default
USBMAP_ROOT=
USBMAP_SRC=${USBMAP_KEXT:-}
[ -n "$USBMAP_SRC" ] || { [ -d "$WORK/prebuilt/AnathemaUSBMap.kext" ] && USBMAP_SRC=$WORK/prebuilt/AnathemaUSBMap.kext; } || true
if [ -n "$USBMAP_SRC" ]; then cp -R "$USBMAP_SRC" "$S/ext_ana/AnathemaUSBMap.kext"; USBMAP_ROOT=net.summyt.anathema.usbmap
elif [ "$(uname)" = Darwin ] && command -v xcrun >/dev/null; then
  rm -rf "$S/usbmap_src"; cp -R "$M27T/kext/AnathemaUSBMap" "$S/usbmap_src"
  (cd "$S/usbmap_src" && bash ./build.sh) >"$S/usbmap_build.log" 2>&1 || { tail -20 "$S/usbmap_build.log" >&2; die "AnathemaUSBMap build failed (log: $S/usbmap_build.log)"; }
  cp -R "$S/usbmap_src/AnathemaUSBMap.kext" "$S/ext_ana/"; USBMAP_ROOT=net.summyt.anathema.usbmap
else log "no AnathemaUSBMap.kext (USBMAP_KEXT unset, not on macOS): USB keeps Apple's first 15 root ports"; fi

# ---- 4. kext collection (+ the IONDRV timing patch)
log "kcbuild (a few minutes)"
O=$S/ext_ovr
python3 "$REPO/tools/kcbuild.py" --kernel "$KDK273/Kernels/kernel" \
  --ext "$S/ext_ana" --ext "$KDKT/Extensions" --ext "$KDK273/Extensions" \
  --prefer-last com.apple.kec.corecrypto --prefer-last com.apple.kec.Compression --prefer-last com.apple.kec.pthread --prefer-last com.apple.kec.Libm \
  --prefer-last com.apple.kec.AppleEncryptedArchive --prefer-last com.apple.kec.XrtHostedXnu --prefer-last com.apple.security.AppleImage4 \
  --override com.apple.filesystems.lifs="$O/lifs.kext" --override com.apple.iokit.CoreAnalyticsFamily="$O/CoreAnalyticsFamily.kext" \
  --override com.apple.iokit.IOHIDFamily="$O/IOHIDFamily.kext" --override com.apple.iokit.IOGraphicsFamily="$O/IOGraphicsFamily.kext" \
  --override com.apple.iokit.IOAcceleratorFamily2="$O/IOAcceleratorFamily2.kext" --override com.apple.AppleGPUWrangler="$O/AppleGPUWrangler.kext" \
  --override com.apple.AppleGraphicsDeviceControl="$O/AppleGraphicsDeviceControl.kext" --override com.apple.driver.AppleAHCIPort="$O/AppleAHCIPort.kext" \
  --strip com.apple.security.AppleImage4:AppleSecurityExtension --strip com.apple.kext.CoreTrust:AppleSecurityExtension \
  --drop-personality com.apple.iokit.IOUSBHostFamily:AppleUSBHostResourcesTypeC --drop-personality com.apple.iokit.IOUSBHostFamily:AppleUSBHostResourcesTypeCBPC \
  --drop-personality com.apple.driver.AppleBusPowerController:AppleBusPowerController \
  --undefer com.apple.driver.usb.IOUSBHostHIDDevice --undefer com.apple.driver.usb.IOUSBHostHIDDeviceSafeBoot \
  --undefer com.apple.iokit.IOHIDEventDriver --undefer com.apple.iokit.IOHIDEventDriverSafeBoot \
  --codeless com.apple.driver.AppleMobileFileIntegrity --base 0xffffff8002000000 --out "$S/xkc_raw.bin" \
  $(cat "$REPO/tools/kc-roots.txt") com.apple.iokit.IOSurface com.apple.iokit.IOAcceleratorFamily2 com.apple.AppleGPUWrangler \
  com.apple.AppleGraphicsDeviceControl net.summyt.anathema.accel $USBMAP_ROOT >"$S/kcbuild.log" 2>&1 || { tail -20 "$S/kcbuild.log" >&2; die "kcbuild failed (log: $S/kcbuild.log)"; }
python3 -I - "$S/xkc_raw.bin" "$S/xkc.bin" <<'PY'
import sys
d = bytearray(open(sys.argv[1], 'rb').read())
pat = bytes.fromhex('48b86c636564aaaaaaaa'); new = bytes.fromhex('48b86c63656400000000'); n = 0
i = d.find(pat)
while i >= 0:
    d[i:i+10] = new; n += 1; i = d.find(pat)
open(sys.argv[2], 'wb').write(d); print('timing patched', n, file=sys.stderr)
if n != 2: sys.exit('expected 2 IONDRV timing hits, got %d' % n)
PY

# ---- 5. UEFI loader
if [ -n "$LOADER" ]; then
  log "loader: prebuilt $LOADER"
  cp "$LOADER" "$S/BOOTX64.EFI"
else
  log "anathema-xboot loader"
  (cd "$REPO" && CARGO_TARGET_DIR="$S/target" cargo build --release --locked --target x86_64-unknown-uefi -p anathema-xboot) >"$S/loader_build.log" 2>&1 \
    || { tail -20 "$S/loader_build.log" >&2; die "loader build failed (log: $S/loader_build.log)"; }
  cp "$S/target/x86_64-unknown-uefi/release/anathema-xboot.efi" "$S/BOOTX64.EFI"
fi

# ---- 6-8. straight copies and small files
cp "$ASSETS/xcp.bin" "$ASSETS/xcp2.bin" "$ASSETS/xcp3.bin" "$S/"
cp "$M27T/debian/xmark-273.bin" "$S/xmark.bin"
printf '%s' "-v keepsyms=1 debug=0x14e npci=0x3000 dart=0 cpus=1 kt_fixed_zones=200 kt_var_heaps=6 rd=uuid boot-uuid=${BOOT_UUID} ipc_control_port_options=0 serial=3 anxlog=1 dk=0x8001 anxcsrint=1" >"$S/xargs.txt"
printf '1' >"$S/xpatch-amd"

# ---- 9. the stick image: 200 MiB FAT32 superfloppy, written with mkfs.vfat + mtools (no mount, no root)
log "stick.img"
IMG=$S/stick.img.part
rm -f "$S/stick.img" "$IMG"
dd if=/dev/null of="$IMG" bs=1 count=0 seek=$IMG_BYTES 2>/dev/null
mkfs.vfat -F 32 -S 512 -n ESP -i 414E4154 "$IMG" >/dev/null || die "mkfs.vfat failed"
for d in ::/EFI ::/EFI/BOOT ::/anathema; do mmd -i "$IMG" "$d"; done
mcopy -o -i "$IMG" "$S/BOOTX64.EFI" ::/EFI/BOOT/BOOTX64.EFI
for f in xkernel xkc.bin xcp.bin xcp2.bin xcp3.bin xmark.bin xargs.txt xpatch-amd; do mcopy -o -i "$IMG" "$S/$f" "::/anathema/$f"; done
# verify what the filesystem holds
bad=0
chk() { [ "$(mcopy -n -i "$IMG" "$2" - | md5f /dev/stdin)" = "$(md5f "$1")" ] || { bad=1; log "image copy of $2 differs"; }; }
chk "$S/BOOTX64.EFI" ::/EFI/BOOT/BOOTX64.EFI
for f in "${NAMES[@]}"; do [ "$f" = BOOTX64.EFI ] || chk "$S/$f" "::/anathema/$f"; done
[ "$bad" = 0 ] || { rm -f "$IMG"; die "stick.img contents differ from the inputs"; }
[ "$(sizef "$IMG")" = "$IMG_BYTES" ] || die "stick.img is $(sizef "$IMG") bytes, expected $IMG_BYTES"
head -c 128 "$IMG" | grep -aq FAT32 || log "warning: stick.img does not look FAT32"
mv "$IMG" "$S/stick.img"

# ---- 10. summary
echo
printf '%-14s %-34s %-34s %s\n' file md5 known-good result
for f in "${NAMES[@]}"; do
  m=$(md5f "$S/$f"); k=$(known "$f")
  if [ "$k" = - ]; then r=n/a; elif [ "$m" = "$k" ]; then r=same; else r=DIFF; log "warning: $f differs from the known-good stick"; fi
  printf '%-14s %-34s %-34s %s\n' "$f" "$m" "$k" "$r"
done
mdir -/ -b -i "$S/stick.img" ::
echo "stick image: $S/stick.img ($IMG_BYTES bytes), boot-uuid $BOOT_UUID"
[ "$BOOT_UUID" != "$PLACEHOLDER_UUID" ] || echo "NOT BOOTABLE YET: run $0 --set-uuid after step 80"
