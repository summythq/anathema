#!/bin/bash
# 70-stick-portable.sh: build the boot stick (a 200 MiB FAT32 ESP image) for the 27.3 target on Linux (or macOS), with
# no Apple tools: GNU md5sum/stat-free, mkfs.vfat + mtools for the image (no root, no loop mount, as usb/make_stick.sh).
#   usage: 70-stick-portable.sh                  build everything
#          70-stick-portable.sh --set-uuid [UUID]  after step 80: set boot-uuid in the finished stick image
#   inputs : KDK M27_KDK_BUILD (builds.conf) under $KDK_DIR (a path; where they come from is not this script's business),
#            our kexts (AnathemaACPIPlatform, AnathemaAccel, AnathemaUSBMap): built from source on macOS with Xcode.
#            Off a Mac the default is Mac-built copies: ACPI_KEXT=, USBMAP_KEXT= (.kext dirs) and ACCEL_KEXT= (the
#            .kext dir or a .tar.gz from kext/AnathemaAccel/package_prebuilt.sh; default
#            $WORK/prebuilt/AnathemaAccel.kext[.tar.gz]). M27_KEXT_LINUX=1 opts in to building them here with LLVM
#            clang + anathema-kextld against the SDK's Kernel.framework headers (tools/m27/kext/fetch_kernel_headers.py
#            puts them in $WORK/sdk; SDK=path overrides); those builds are not yet shown equivalent to the Mac ones,
#            the loader: LOADER_EFI=path or $WORK/prebuilt/BOOTX64.EFI, else built with cargo (needs the
#            x86_64-unknown-uefi rust target),
#            $WORK/target_uuid if it exists (else a placeholder: the stick is not bootable until --set-uuid)
#            $WORK/trustcache.bin from step 81 if it exists (compiled into AnathemaAMFI; its build UUID must be the
#            boot-uuid's: a list from another build is refused)
#   env    : M27_CPUS=0 leaves cpus=1 out of the boot-args (every processor starts)
#            M27_TRUST_CACHE=0 builds AnathemaAMFI without the trust cache (anchor apple fails for m27aot builds)
#   outputs: $WORK/stick/{xkernel,xkc.bin,BOOTX64.EFI,xcp*.bin,xmark.bin,xargs.txt,xpatch-amd,stick.img}
# Needs: python3 mkfs.vfat mmd mcopy mdir md5sum (+ cargo when no prebuilt loader). DEB=local: DEBDIR is a local path.
set -euo pipefail
. "$(dirname "$0")/config.sh"
need_kexts
export PATH=$PATH:/usr/sbin:/sbin
export MTOOLS_SKIP_CHECK=1

S=$WORK/stick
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
    if [ -z "${INST_LOG:-}" ] && [ "$INSTALL" = host ] && [ -s "$WORK/target_uuid" ] && ! rsh "test -f $DEBDIR/$NAME-inst.log"; then
      LOGTXT="inst: UUID $(head -n1 "$WORK/target_uuid" | tr -d '[:space:]')"   # host path: 81-install-host.sh made the volume and wrote it
    elif [ -n "${INST_LOG:-}" ]; then LOGTXT=$(tr -d '\r' <"$INST_LOG")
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
  # the collection's trust cache (if any) names the volume it was made for: a new volume needs a new stick
  if [ -f "$WORK/trustcache.bin" ] && ! "$(media_bin)" trust-cache-info "$WORK/trustcache.bin" --uuid "$U" >/dev/null 2>&1; then
    log "warning: $WORK/trustcache.bin is not for volume $U: run step 81 and this step again, or the stick's trust cache lists another build"
  fi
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
require_target_kdk
LIST_ARGS=$(stick_list_args later)
if [ -f "$WORK/target_uuid" ]; then
  BOOT_UUID=$(head -n1 "$WORK/target_uuid" | tr -d '[:space:]')
  [[ $BOOT_UUID =~ $UUID_RE ]] || die "$WORK/target_uuid does not hold a uuid: '$BOOT_UUID'"
else
  BOOT_UUID=$PLACEHOLDER_UUID
  log "no $WORK/target_uuid yet: boot-uuid is a placeholder, run '$0 --set-uuid' after step 80"
fi
for f in "$REPO/tools/kcbuild.py" "$REPO/tools/kc-roots.txt" "$M27T/kpatch_csvalid.py" "$M27T/debian/xmark-273.bin" \
         "$ASSETS/xcp.bin" "$ASSETS/xcp2.bin" "$ASSETS/xcp3.bin"; do [ -f "$f" ] || die "missing repo file $f"; done

# our kexts build from source with Xcode on macOS, or on Linux with kext/portable (LLVM clang + anathema-kextld)
# once the SDK's kernel headers are in $SDK (kext/fetch_kernel_headers.py)
KEXT_SDK=${SDK:-$WORK/sdk/MacOSX.sdk}
if [ "$(uname)" = Darwin ] && command -v xcrun >/dev/null; then KEXT_BUILD=native
elif [ "${M27_KEXT_LINUX:-0}" = 1 ]; then
  [ -d "$KEXT_SDK/System/Library/Frameworks/Kernel.framework/Headers/IOKit" ] || die "M27_KEXT_LINUX=1 needs the kernel headers in $KEXT_SDK (run tools/m27/kext/fetch_kernel_headers.py)"
  KEXT_BUILD=portable; need clang
  echo "warning: M27_KEXT_LINUX=1: our kexts are built here with LLVM clang + anathema-kextld. These builds are not yet shown equivalent to the Mac-built ones (tools/m27/kext/README.md has the comparison)" >&2
else KEXT_BUILD=; fi
# Mac-built kexts are the default off a Mac: the Linux build is opt-in until its output is shown equivalent
KEXT_HOW="a Mac-built one, or M27_KEXT_LINUX=1 to build it here (needs tools/m27/kext/fetch_kernel_headers.py)"
# kext_build NAME: build kext/NAME in a copy (the repo stays clean) and put NAME.kext in $S/ext_ana
kext_build() {
  local src=$S/${1}_src
  rm -rf "$src" "$S/shared"; cp -R "$M27T/kext/$1" "$src"
  cp -R "$M27T/kext/shared" "$S/shared" # some sources include ../shared/*.h
  if [ "$KEXT_BUILD" = native ]; then (cd "$src" && bash ./build.sh) >"$S/${1}_build.log" 2>&1
  else SDK=$KEXT_SDK bash "$M27T/kext/portable/build.sh" "$src" >"$S/${1}_build.log" 2>&1; fi ||
    { grep -m10 -E 'error|anathema-kextld' "$S/${1}_build.log" >&2; die "$1 build failed (log: $S/${1}_build.log)"; }
  cp -R "$src/$1.kext" "$S/ext_ana/"
}

# AnathemaAccel: built from source when we can (above), else prebuilt (kext/AnathemaAccel/package_prebuilt.sh on a Mac)
ACCEL_SRC=${ACCEL_KEXT:-}
if [ -z "$ACCEL_SRC" ]; then
  for c in "$WORK/prebuilt/AnathemaAccel.kext" "$WORK/prebuilt/AnathemaAccel.kext.tar.gz"; do [ -e "$c" ] && { ACCEL_SRC=$c; break; }; done
fi
if [ -z "$ACCEL_SRC" ]; then
  if [ -n "$KEXT_BUILD" ]; then ACCEL_SRC=BUILD
  else die "no AnathemaAccel.kext: $KEXT_HOW. For a Mac-built one set ACCEL_KEXT=path (kext dir or .tar.gz from kext/AnathemaAccel/package_prebuilt.sh) or put it in $WORK/prebuilt/"; fi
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
if [ "$KEXT_BUILD" = portable ] && [ -z "${KEXTLD:-}" ]; then
  need cargo; log "anathema-kextld"
  (cd "$REPO" && cargo build -q --release -p anathema-kc --bin anathema-kextld) || die "anathema-kextld build failed"
fi

# ---- 1. xkernel: the 27.3 kernel with the CoreTrust/csvalid patch
log "xkernel"
python3 "$M27T/kpatch_csvalid.py" "$KDK273/Kernels/kernel" "$S/xkernel" >/dev/null

# ---- 2. kext overrides (copyClientEntitlement import renamed)
log "kext overrides"
rm -rf "$S/ext_ovr"
python3 -I "$P/gen_kext_overrides.py" "$S/ext_ovr" "$KDK273/Extensions" "$KDK273/Extensions" IOGraphicsFamily AppleGPUWrangler AppleGraphicsDeviceControl IOAcceleratorFamily2 CoreAnalyticsFamily IONetworkingFamily IOAudioFamily >/dev/null
python3 -I "$P/gen_ahci_override.py" "$S/ext_ovr/AppleAHCIPort.kext" "$KDK273/Extensions/AppleAHCIPort.kext" >/dev/null

# ---- 3. AnathemaAccel: the prebuilt kext goes into $S/ext_ana (checked: Info.plist, a Mach-O kext binary, our bundle id)
log "AnathemaAccel ($ACCEL_SRC)"
rm -rf "$S/shared"; cp -R "$M27T/kext/shared" "$S/shared"   # the kext copies next to it include ../shared/*.h
rm -rf "$S/accel_src" "$S/ext_ana"; mkdir -p "$S/ext_ana"
if [ "$ACCEL_SRC" = BUILD ]; then
  kext_build AnathemaAccel
elif [ -d "$ACCEL_SRC" ]; then cp -R "$ACCEL_SRC" "$S/ext_ana/AnathemaAccel.kext"
else tar -xzf "$ACCEL_SRC" -C "$S/ext_ana"; fi
K=$S/ext_ana/AnathemaAccel.kext/Contents
[ -f "$K/Info.plist" ] && [ -f "$K/MacOS/AnathemaAccel" ] || die "AnathemaAccel.kext is not a kext bundle (need Contents/Info.plist and Contents/MacOS/AnathemaAccel)"
[ "$(head -c4 "$K/MacOS/AnathemaAccel" | od -An -tx1 | tr -d ' \n')" = cffaedfe ] || die "AnathemaAccel binary is not an x86_64 Mach-O"
grep -aq net.summyt.anathema.accel "$K/Info.plist" || die "Info.plist is not net.summyt.anathema.accel"
# AnathemaUSBMap (the loader's USB port map, see kext/AnathemaUSBMap): USBMAP_KEXT=prebuilt .kext dir, else
# $WORK/prebuilt/AnathemaUSBMap.kext, else built (as above); without it the stick works with Apple's first-15-ports default
USBMAP_ROOT=
USBMAP_SRC=${USBMAP_KEXT:-}
[ -n "$USBMAP_SRC" ] || { [ -d "$WORK/prebuilt/AnathemaUSBMap.kext" ] && USBMAP_SRC=$WORK/prebuilt/AnathemaUSBMap.kext; } || true
if [ -n "$USBMAP_SRC" ]; then cp -R "$USBMAP_SRC" "$S/ext_ana/AnathemaUSBMap.kext"; USBMAP_ROOT=net.summyt.anathema.usbmap
elif [ -n "$KEXT_BUILD" ]; then log "AnathemaUSBMap ($KEXT_BUILD build)"; kext_build AnathemaUSBMap; USBMAP_ROOT=net.summyt.anathema.usbmap
else log "no AnathemaUSBMap.kext (USBMAP_KEXT unset, M27_KEXT_LINUX not 1): USB keeps Apple's first 15 root ports"; fi
# AnathemaAMFI (kext/AnathemaAMFI): answers dyld's launch policy question, which nothing does while Apple's AMFI is
# codeless. Without it dyld denies @executable_path/@rpath loads, so ordinary third-party apps do not start.
# It also answers Security.framework's trust cache query (AMFI call 0x5f, what `anchor apple` asks first) from the
# list step 81 made of this build's m27aot outputs and unchanged Apple binaries, compiled into the kext here, so the
# list is inside the kext collection.
# Both relax a security check (see its policy.c and kext/README.md). It also answers the kernel's entitlement queries
# (it takes over the AMFI interface); the loader refuses a kext collection without it (boot_data.rs amfi_pairing).
AMFI_ROOT=; TC=
if [ "${M27_AMFI_POLICY:-1}" != 1 ]; then die "M27_AMFI_POLICY=0: without AnathemaAMFI nothing answers the kernel's entitlement queries, and the loader refuses such a kext collection"
elif [ -n "$KEXT_BUILD" ]; then
  if [ "${M27_TRUST_CACHE:-1}" = 1 ] && [ -f "$WORK/trustcache.bin" ]; then
    TC=$WORK/trustcache.bin
    [ "$BOOT_UUID" != "$PLACEHOLDER_UUID" ] || die "$TC exists but there is no target_uuid to check it against (run step 81 again, or M27_TRUST_CACHE=0)"
    "$(media_bin)" trust-cache-info "$TC" --uuid "$BOOT_UUID" >&2 || die "$TC does not belong to volume $BOOT_UUID (run step 81 again, or M27_TRUST_CACHE=0)"
    log "AnathemaAMFI ($KEXT_BUILD build) with the trust cache of volume $BOOT_UUID"
  else
    log "AnathemaAMFI ($KEXT_BUILD build) without a trust cache (no $WORK/trustcache.bin or M27_TRUST_CACHE=0): call 0x5f answers 0 for every cdhash"
  fi
  ANX_TRUST_CACHE=$TC; export ANX_TRUST_CACHE
  kext_build AnathemaAMFI; AMFI_ROOT=net.summyt.anathema.amfi
  unset ANX_TRUST_CACHE
else die "no kext compiler for AnathemaAMFI ($KEXT_HOW): the loader refuses a kext collection without it, so this stick would not start macOS"; fi
# AnathemaSandbox (kext/AnathemaSandbox, bundle id com.apple.security.sandbox): 27.3 ships Sandbox.kext for arm64 only,
# and Apple's x86_64 Quarantine.kext links against it. $S/ext_ana comes before the KDK in kcbuild's search path, so ours
# is the one taken and the real Quarantine.kext loads from the KDK. xcp3 no longer registers a sandbox stand-in and
# AnathemaAMFI no longer has the quarantine one, so without these two the system has neither policy.
# SANDBOX_KEXT=prebuilt .kext dir, else built.
SBX_ROOTS="com.apple.security.sandbox com.apple.security.quarantine"
if [ -n "${SANDBOX_KEXT:-}" ]; then cp -R "$SANDBOX_KEXT" "$S/ext_ana/AnathemaSandbox.kext"
elif [ -n "$KEXT_BUILD" ]; then log "AnathemaSandbox ($KEXT_BUILD build) + Apple's Quarantine.kext"; kext_build AnathemaSandbox
else die "no AnathemaSandbox.kext: SANDBOX_KEXT=path to $KEXT_HOW"; fi
# the platform driver: 27.3 has no x86 AppleACPIPlatform/APIC/RTC, ours replaces them (kext/AnathemaACPIPlatform, with
# Intel's ACPICA under its BSD licence, see THIRD_PARTY.md). Without it the kernel panics "Unable to find driver for
# this platform", so it is required: ACPI_KEXT=prebuilt .kext dir, else built.
ACPI_ROOTS="com.apple.iokit.IOACPIFamily net.summyt.anathema.acpi"
if [ -n "${ACPI_KEXT:-}" ]; then cp -R "$ACPI_KEXT" "$S/ext_ana/AnathemaACPIPlatform.kext"
elif [ -n "$KEXT_BUILD" ]; then log "AnathemaACPIPlatform ($KEXT_BUILD build)"; kext_build AnathemaACPIPlatform
else die "no AnathemaACPIPlatform.kext: ACPI_KEXT=path to $KEXT_HOW"; fi

# M27_NET=1 (experimental, off by default): Apple's networking stack and its x86 Ethernet drivers, IONetworkingFamily
# with the entitlement shim from gen_kext_overrides.py, and AnathemaEM, our port of OpenBSD's em(4), for Intel's
# gigabit parts: the chipset LAN (82577/82578, 82579, I217, I218, I219 up to Panther Lake), the 82574L (QEMU's e1000e),
# the 82540EM (QEMU's e1000), the I210/I211, I350 and 82576. Tested on QEMU models only, no real card yet.
# M27_NET_GBE=1 builds the older AnathemaGbE in its place (82540EM, 82574L and the chipset LAN only; the I210/I350/82576
# then have no driver): one of the two, never both, since they match the same cards.
# M27_NET_EM=1 is what selected AnathemaEM before it took over; it is still accepted and changes nothing.
NET_ROOTS=; NET_OVR=
if [ "${M27_NET:-0}" = 1 ]; then
  [ -n "$KEXT_BUILD" ] || die "M27_NET=1 builds AnathemaEM from source: on Linux that needs M27_KEXT_LINUX=1 (and tools/m27/kext/fetch_kernel_headers.py)"
  echo "warning: M27_NET=1: when an interface comes up, launchd calls sandbox_check_network. The system disk needs the m27aot bridge entry for it (tools/m27/aot/src/bridge.rs); without it launchd crashes and the kernel panics" >&2
  if [ "${M27_NET_GBE:-0}" = 1 ]; then
    log "AnathemaGbE ($KEXT_BUILD build, M27_NET_GBE)"; kext_build AnathemaGbE; ETH_ROOT=net.summyt.anathema.gbe
  else
    log "AnathemaEM ($KEXT_BUILD build)"; kext_build AnathemaEM; ETH_ROOT=net.summyt.anathema.em
  fi
  NET_ROOTS="com.apple.iokit.IONetworkingFamily com.apple.driver.AppleEthernetRL com.apple.driver.usb.cdc.ecm com.apple.driver.usb.ethernet.asix com.apple.driver.AppleEthernetAquantiaAqtion com.apple.iokit.AppleBCM5701Ethernet com.apple.driver.AppleVirtIO $ETH_ROOT"
  NET_OVR="--override com.apple.iokit.IONetworkingFamily=$S/ext_ovr/IONetworkingFamily.kext --undefer com.apple.driver.usb.cdc --undefer com.apple.driver.usb.cdc.ecm"
elif [ "${M27_NET_EM:-0}" = 1 ] || [ "${M27_NET_GBE:-0}" = 1 ]; then
  die "M27_NET_EM and M27_NET_GBE need M27_NET=1 (the Ethernet drivers sit on IONetworkingFamily)"
fi
# M27_NET_MSK=1 (experimental, needs M27_NET=1; tested on QEMU's yukon model, an 88E8057): AnathemaMSK, our port of
# OpenBSD's msk(4) for Marvell Yukon-2 gigabit Ethernet (88E8057/8056/8055/8053/8040/8036 and the rest of the family),
# built here with kextld.
if [ "${M27_NET_MSK:-0}" = 1 ]; then
  [ "${M27_NET:-0}" = 1 ] || die "M27_NET_MSK needs M27_NET=1 (AnathemaMSK sits on IONetworkingFamily)"
  log "AnathemaMSK ($KEXT_BUILD build)"; kext_build AnathemaMSK
  NET_ROOTS="$NET_ROOTS net.summyt.anathema.msk"
fi
# M27_NET_AXEN=1 (experimental, needs M27_NET=1; tested on QEMU's usb-ax88179 model): AnathemaAXEN, our port of
# OpenBSD's axen(4) for the ASIX AX88179 USB 3.0 gigabit adapter (macOS has no driver for it), built here with kextld.
# An IOUSBHost interface driver: IOUSBHostFamily and AppleUSBHostCompositeDevice are in every collection already.
if [ "${M27_NET_AXEN:-0}" = 1 ]; then
  [ "${M27_NET:-0}" = 1 ] || die "M27_NET_AXEN needs M27_NET=1 (AnathemaAXEN sits on IONetworkingFamily)"
  log "AnathemaAXEN ($KEXT_BUILD build)"; kext_build AnathemaAXEN
  NET_ROOTS="$NET_ROOTS net.summyt.anathema.axen"
fi
# M27_NET_IGC=1 (experimental, needs M27_NET=1; tested only on QEMU's emulated I226-V, no real card yet): AnathemaIGC,
# a port of OpenBSD's igc(4) for the Intel I225/I226 2.5 gigabit controllers, built here with kextld
if [ "${M27_NET_IGC:-0}" = 1 ]; then
  [ "${M27_NET:-0}" = 1 ] || die "M27_NET_IGC needs M27_NET=1 (AnathemaIGC sits on IONetworkingFamily)"
  log "AnathemaIGC ($KEXT_BUILD build)"; kext_build AnathemaIGC
  NET_ROOTS="$NET_ROOTS net.summyt.anathema.igc"
fi
# M27_NET_RE=1 (experimental, needs M27_NET=1; tested on QEMU's rtl8168 model, an RTL8168F): AnathemaRE, our port of
# OpenBSD's re(4) for Realtek RTL8111/8168 (and the RTL8169/810x parts re(4) drives), built here with kextld. It takes
# the place of the GPLv2 RealtekRTL8111 (70-stick.sh M27_NET_3P), which this step never adds; if a collection ever has
# both, AnathemaRE's IOProbeScore of 10000 wins the match.
if [ "${M27_NET_RE:-0}" = 1 ]; then
  [ "${M27_NET:-0}" = 1 ] || die "M27_NET_RE needs M27_NET=1 (AnathemaRE sits on IONetworkingFamily)"
  log "AnathemaRE ($KEXT_BUILD build)"; kext_build AnathemaRE
  NET_ROOTS="$NET_ROOTS net.summyt.anathema.re"
fi
# AnathemaRGE, a port of OpenBSD's rge(4) for the Realtek RTL8125A/B/BP/D and RTL8126 (one real
# RTL8125B board at 1 Gbit, the rest on QEMU's rtl8125 model). On every M27_NET=1 stick: Apple's AppleEthernetRL matches those chips too but refuses every revision except the
# RTL8125CP, so without this one they have no en0. AnathemaRGE's probe reads the revision and leaves the CP to Apple's.
# Realtek's MAC and PHY microcode is compiled in: kext/AnathemaRGE/fetch_firmware.py downloads OpenBSD's rgemcode.h at a
# pinned revision (hash checked; RGE_MCODE=path for a local copy) when the kext is built, and Realtek's notice is copied
# next to the stick. M27_NET_RGE=0 leaves it out.
if [ "${M27_NET:-0}" != 1 ]; then
  [ "${M27_NET_RGE:-0}" != 1 ] || die "M27_NET_RGE=1 needs M27_NET=1 (AnathemaRGE sits on IONetworkingFamily)"
elif [ "${M27_NET_RGE:-1}" = 1 ]; then
  log "AnathemaRGE ($KEXT_BUILD build)"; kext_build AnathemaRGE
  cp "$S/AnathemaRGE_src/rge-license" "$S/LICENCE.rge_firmware"
  grep -q 'Realtek Semiconductor' "$S/LICENCE.rge_firmware" || die "no Realtek notice for AnathemaRGE's microcode (rge-license)"
  NET_ROOTS="$NET_ROOTS net.summyt.anathema.rge"
fi
# M27_NET_IX=1 (experimental, needs M27_NET=1; tested only on QEMU's emulated X550/X540/82599, no real card yet): AnathemaIX,
# a port of OpenBSD's ix(4) for the Intel 82599/X520, X540 and X550 10 gigabit controllers, built here with kextld
if [ "${M27_NET_IX:-0}" = 1 ]; then
  [ "${M27_NET:-0}" = 1 ] || die "M27_NET_IX needs M27_NET=1 (AnathemaIX sits on IONetworkingFamily)"
  log "AnathemaIX ($KEXT_BUILD build)"; kext_build AnathemaIX
  NET_ROOTS="$NET_ROOTS net.summyt.anathema.ix"
fi
# M27_NET_ALC=1 (experimental, needs M27_NET=1; tested on QEMU's ar8171 model, an AR8171 that can also pose as an
# AR8161 or Killer E2200/E2400/E2500): AnathemaALC, our port of FreeBSD's alc(4) for the Qualcomm Atheros AR816x/AR817x
# and the Killer E2200/E2400/E2500, built here with kextld. It takes the place of the GPLv2 AtherosE2200Ethernet
# (70-stick.sh M27_NET_3P), which this step never adds.
if [ "${M27_NET_ALC:-0}" = 1 ]; then
  [ "${M27_NET:-0}" = 1 ] || die "M27_NET_ALC needs M27_NET=1 (AnathemaALC sits on IONetworkingFamily)"
  log "AnathemaALC ($KEXT_BUILD build)"; kext_build AnathemaALC
  NET_ROOTS="$NET_ROOTS net.summyt.anathema.alc"
fi
# AnathemaBGE, our port of OpenBSD's bge(4) for the Broadcom BCM57765 family, built here with kextld. On every M27_NET=1
# stick, in place of Apple's AppleBCM5701Ethernet: that one needs an IOMapper (VT-d), which this platform does not
# have, and cannot start without it ("MyAllocIOBuffer - failed to get physical address"). M27_NET_BGE=0 puts Apple's
# back, for testing it. Tested only on QEMU's bcm57766 model.
if [ "${M27_NET_BGE:-${M27_NET:-0}}" = 1 ]; then
  [ "${M27_NET:-0}" = 1 ] || die "M27_NET_BGE needs M27_NET=1 (AnathemaBGE sits on IONetworkingFamily)"
  log "AnathemaBGE ($KEXT_BUILD build)"; kext_build AnathemaBGE
  NET_ROOTS="${NET_ROOTS/ com.apple.iokit.AppleBCM5701Ethernet/} net.summyt.anathema.bge"
fi
# AnathemaAQ, an Aquantia Atlantic driver (AQC100-112, and the AQ2 AQC113 family) ported from OpenBSD's aq(4), built here
# with kextld. On every M27_NET=1 stick, in place of Apple's AppleEthernetAquantiaAqtion: that one needs an IOMapper
# (VT-d), which this platform does not have, and corrupts traffic without it (see the kext's README). M27_NET_AQ=0
# puts Apple's back, for testing it. Tested only on QEMU's model.
if [ "${M27_NET_AQ:-${M27_NET:-0}}" = 1 ]; then
  [ "${M27_NET:-0}" = 1 ] || die "M27_NET_AQ needs M27_NET=1 (AnathemaAQ sits on IONetworkingFamily)"
  log "AnathemaAQ ($KEXT_BUILD build)"; kext_build AnathemaAQ
  NET_ROOTS="${NET_ROOTS/ com.apple.driver.AppleEthernetAquantiaAqtion/} net.summyt.anathema.aq"
fi

# M27_NET_URE=1 (experimental, needs M27_NET=1; tested on QEMU's usb-rtl8153 and usb-rtl8156 models only, no real
# adapter yet): Realtek RTL8153 and RTL8156/8156B (2.5G) USB adapters through Apple's own drivers.
# AppleUSBRealtek8153Patcher matches 26 brands' IDs on IOUSBHostDevice (0bda:8156 among Realtek's own) and, for the
# chip versions it knows, loads Realtek's MCU patch over the vendor protocol; then AppleUSBCDCCompositeDevice selects
# the adapter's CDC configuration: ECM on the RTL8153, driven by AppleUSBECM (rooted by M27_NET), NCM on the RTL8156,
# driven by AppleUSBNCM (en0 at 2500Base-T). On the model an unlisted ID still came up through ECM, without the patch.
# NCM needs a QEMU whose xHCI raises the TD-end event after a mid-TD short packet (AppleUSBNCM's 32 KB reads never
# complete otherwise). Neither kext is there otherwise.
if [ "${M27_NET_URE:-0}" = 1 ]; then
  [ "${M27_NET:-0}" = 1 ] || die "M27_NET_URE needs M27_NET=1 (the CDC drivers sit on IONetworkingFamily)"
  NET_ROOTS="$NET_ROOTS com.apple.driver.usb.realtek8153patcher com.apple.driver.usb.cdc.ncm"
fi

# M27_NET_URE_DRIVER=1 selects the vendor interface on the P1 adapter. The
# separate M27_NET_URE option above still enables Apple's CDC drivers.
if [ "${M27_NET_URE_DRIVER:-0}" = 1 ]; then
  [ "${M27_NET:-0}" = 1 ] || die "M27_NET_URE_DRIVER needs M27_NET=1"
  [ -n "$KEXT_BUILD" ] || die "M27_NET_URE_DRIVER requires a source build"
  log "AnathemaURE ($KEXT_BUILD build)"; kext_build AnathemaURE
  cp "$M27T/kext/AnathemaURE/LICENSE" "$S/LICENSE.AnathemaURE"
  NET_ROOTS="$NET_ROOTS net.summyt.anathema.ure"
fi

# M27_HDA=1 (experimental, off by default; as in 70-stick.sh): onboard audio through Anathema's own HDA driver
# (kext/AnathemaHDA). 27 ships no AppleHDA; IOAudioFamily comes from the 27.3 KDK, with the entitlement shim from
# gen_kext_overrides.py: its user client wants com.apple.private.audio.driver-host, which the AMFI stand-in cannot see.
if [ "${M27_HDA:-0}" = 1 ]; then
  [ -n "$KEXT_BUILD" ] || die "M27_HDA=1 builds AnathemaHDA from source: on Linux that needs M27_KEXT_LINUX=1 (and tools/m27/kext/fetch_kernel_headers.py)"
  log "AnathemaHDA ($KEXT_BUILD build)"; kext_build AnathemaHDA
  NET_ROOTS="$NET_ROOTS net.summyt.anathema.hda"
  NET_OVR="$NET_OVR --override com.apple.iokit.IOAudioFamily=$S/ext_ovr/IOAudioFamily.kext"
fi

# M27_WIFI (experimental, needs M27_NET=1; tested only on emulated cards in QEMU, no real card yet): an Intel Wi-Fi 6
# driver (AX200, AX210, and the integrated AX201/AX101/AX203/AX211), built here with kextld. Intel's firmware is embedded at build
# time and never committed: unless IWL_FW names one iwlwifi-*.ucode[.zst], drivers/wifi/fetch_firmware.py downloads the
# pinned linux-firmware files for all those chips and Intel's licence into $WORK/fw (hashes checked), so every stick
# carries the same firmware; the driver picks the file by chip. The licence is copied next to the stick: Intel
# requires it with anything that contains the firmware. Pick one, both match the same cards:
#   native: AnxWiFi80211, a real macOS Wi-Fi interface (IO80211Family), so System Settings and the menu bar scan and join
#   intel:  AnathemaWiFi, the same chip code behind a plain Ethernet interface; the network comes from boot-args
#           (anxwifi_ssid=, anxwifi_psk=) or the net.anxwifi.* sysctls. Boot-args are plain text on the stick and
#           readable by every local user, so anxwifi_psk exposes the Wi-Fi password (sudo sysctl -w net.anxwifi.psk=...
#           after boot does not); anxwifi_ctl_anybody=1 lets any local user join, leave, power and re-MAC the card.
#           It is the bring-up and fallback driver.
# M27_WIFI_QWX=1 (with M27_WIFI) adds the Qualcomm backend to whichever driver it is: WCN6855 (17cb:1103, QCNFA765) and
# QCA6390 (17cb:1101). Tested only on an emulated card too. Qualcomm's firmware (17 MB) is fetched and embedded the same way,
# and its licence and notices are copied next to the stick.
# M27_WIFI_MT76=1 (with M27_WIFI) adds the MediaTek backend to whichever driver it is: MT7921 (14c3:7961, 0608 = AMD
# RZ608) and MT7922 (14c3:7922, 0616 = AMD RZ616). Tested only on emulated cards too. MediaTek's firmware (2.2 MB) is
# fetched and embedded the same way, and its licence is copied next to the stick.
# M27_WIFI_RTW89=1 (with M27_WIFI) adds the Realtek backend: RTL8852CE (10ec:c852). Tested only on an emulated card too.
# Realtek's firmware (2.7 MB) is fetched and embedded the same way; its licence and the driver's go next to the stick.
[ "${M27_WIFI:-}" = 1 ] && M27_WIFI=intel   # as 70-stick.sh and the docs: 1 means intel
case ${M27_WIFI:-} in
  "") ;;
  native|intel)
    [ "${M27_NET:-0}" = 1 ] || die "M27_WIFI needs M27_NET=1 (the Wi-Fi drivers sit on IONetworkingFamily)"
    if [ -z "${IWL_FW:-}" ]; then
      log "Intel Wi-Fi firmware (linux-firmware, pinned)"
      python3 -I "$M27T/drivers/wifi/fetch_firmware.py" "$WORK/fw" >&2 || die "firmware download failed (or set IWL_FW=path to one iwlwifi-*.ucode)"
      unset IWL_FW; export IWL_FW_DIR=$WORK/fw   # the build embeds every file the backend knows, and picks by chip
      cp "$WORK/fw/LICENCE.iwlwifi_firmware" "$S/LICENCE.iwlwifi_firmware"
    else
      [ -f "$IWL_FW" ] || die "IWL_FW=$IWL_FW: no such file"
      log "Intel Wi-Fi firmware only from IWL_FW=$IWL_FW: hand the stick out only with Intel's LICENCE.iwlwifi_firmware"
      export IWL_FW
    fi
    if [ "${M27_WIFI_QWX:-0}" = 1 ]; then
      log "Qualcomm WCN6855/QCA6390 firmware (linux-firmware, pinned)"
      python3 -I "$M27T/drivers/wifi/fetch_firmware_ath11k.py" "$WORK/fw/ath11k" >&2 || die "Qualcomm firmware download failed"
      export QWX_FW_DIR=$WORK/fw/ath11k
      cp "$QWX_FW_DIR/LICENSE.QualcommAtheros_ath10k" "$S/LICENSE.QualcommAtheros_ath10k"
      for c in WCN6855 QCA6390; do cp "$QWX_FW_DIR/$c/hw2.0/Notice.txt" "$S/Notice.ath11k-$c.txt"; done
    fi
    if [ "${M27_WIFI_MT76:-0}" = 1 ]; then
      log "MediaTek MT7921/MT7922 firmware (linux-firmware, pinned)"
      python3 -I "$M27T/drivers/wifi/fetch_firmware_mt76.py" "$WORK/fw/mt76" >&2 || die "MediaTek firmware download failed"
      export MT76_FW_DIR=$WORK/fw/mt76
      cp "$MT76_FW_DIR/LICENCE.mediatek" "$S/LICENCE.mediatek"
      # two functions of the driver are MediaTek's under the Clear BSD licence: its notice goes with the binary too
      sed -n '2,/^ \*\/$/p' "$M27T/kext/AnathemaWiFi/src/mt76/mt76_clear.h" > "$S/NOTICE.mt76-BSD-3-Clause-Clear"
    fi
    if [ "${M27_WIFI_RTW89:-0}" = 1 ]; then
      log "Realtek RTL8852CE firmware (linux-firmware, pinned)"
      python3 -I "$M27T/drivers/wifi/fetch_firmware_rtw89.py" "$WORK/fw/rtw89" >&2 || die "Realtek firmware download failed"
      export RTW89_FW_DIR=$WORK/fw/rtw89
      cp "$RTW89_FW_DIR/LICENCE.rtlwifi_firmware.txt" "$S/LICENCE.rtlwifi_firmware.txt"
      cp "$M27T/kext/AnathemaWiFi/src/rtw89/linux/LICENSE.BSD-3-Clause" "$S/LICENSE.rtw89-BSD-3-Clause"
    fi
    if [ "$M27_WIFI" = native ]; then
      log "AnxWiFi80211 ($KEXT_BUILD build)"; ANX_INTEL_SRC=$M27T/kext/AnathemaWiFi kext_build AnxWiFi80211
      NET_ROOTS="$NET_ROOTS com.apple.iokit.IOSkywalkFamily com.apple.driver.corecapture com.apple.iokit.IO80211Family net.summyt.anathema.io80211"
    else
      log "AnathemaWiFi ($KEXT_BUILD build)"; kext_build AnathemaWiFi
      NET_ROOTS="$NET_ROOTS net.summyt.anathema.wifi"
    fi ;;
  *) die "M27_WIFI must be native or intel, not '$M27_WIFI'" ;;
esac

# A laptop's own keyboard and touchpad, in by default where kexts are built from source (M27_INPUT=0 leaves them out):
# PS/2 (kext/AnathemaPS2) and HID over I2C (kext/AnathemaI2CHID), with the AMD GPIO controller a touchpad's interrupt
# comes through on AMD laptops (kext/AnathemaAMDGPIO). They look for their devices in ACPI and touch nothing without them.
# M27_LAPTOP=1 (experimental, off by default; as in 70-stick.sh) adds ACPI battery, AC, lid, backlight and embedded
# controller (kext/AnathemaPlatform), and boot-arg anacpi_events=1, which gives it the firmware's ACPI events (Notify());
# without it it polls. It also adds AMD's hardware P-states (kext/AnathemaCPPC, boot-arg anxcppc=0 turns it off).
LAPTOP_ROOTS=; LAPTOP_ARGS=
if [ -n "$KEXT_BUILD" ] && [ "${M27_INPUT:-1}" = 1 ]; then
  for k in AnathemaPS2 AnathemaI2CHID AnathemaAMDGPIO; do log "$k ($KEXT_BUILD build)"; kext_build $k; done
  LAPTOP_ROOTS="net.summyt.anathema.ps2 net.summyt.anathema.i2chid net.summyt.anathema.amdgpio"
fi
# For lid bring-up leave the battery, panel and ACPI event policy unchanged.
if [ "${M27_LID:-0}" != 0 ]; then
  [ "${M27_LAPTOP:-0}" = 0 ] || die "M27_LID requires M27_LAPTOP=0"
  [ -n "$KEXT_BUILD" ] || die "M27_LID needs a source build"
  case "$M27_LID" in observe|policy) ;; *) die "M27_LID must be 0, observe or policy" ;; esac
  kext_build AnathemaPlatform
  lid_options=("$M27_LID")
  if [ "${M27_LPS0_METRICS:-0}" = 1 ]; then lid_options+=(--metrics); fi
  if [ "${M27_LID_BATTERY:-0}" = 1 ]; then lid_options+=(--battery); fi
  python3 -I "$P/lid-config.py" "$S/ext_ana/AnathemaPlatform.kext/Contents/Info.plist" "${lid_options[@]}"
  LAPTOP_ROOTS="$LAPTOP_ROOTS net.summyt.anathema.platform"
fi
if [ "${M27_LAPTOP:-0}" = 1 ]; then
  [ -n "$KEXT_BUILD" ] || die "M27_LAPTOP=1 builds its drivers from source: on Linux that needs M27_KEXT_LINUX=1 (and tools/m27/kext/fetch_kernel_headers.py)"
  for k in AnathemaPlatform AnathemaCPPC; do log "$k ($KEXT_BUILD build)"; kext_build $k; done
  LAPTOP_ROOTS="$LAPTOP_ROOTS net.summyt.anathema.platform net.summyt.anathema.cppc"; LAPTOP_ARGS=" anacpi_events=1"
fi
# The P1 Gen 7 GOP console is outside the Intel display controller's BARs.
if [ "${M27_FBMEM:-0}" = 1 ]; then
  [ -n "$KEXT_BUILD" ] || die "M27_FBMEM needs a source build (M27_KEXT_LINUX=1 on Linux)"
  log "AnathemaFBMem ($KEXT_BUILD build)"; kext_build AnathemaFBMem
  LAPTOP_ROOTS="$LAPTOP_ROOTS net.summyt.anathema.fbmem"
fi
# M27_HWP=1 (experimental, off by default; run on one Core Ultra 7 165H): Intel's hardware P-states for processors the
# loader shows to the kernel as a Haswell (kext/AnathemaHWP). The kext does nothing without boot-arg anxhwp=2, added here.
if [ "${M27_HWP:-0}" = 1 ]; then
  [ -n "$KEXT_BUILD" ] || die "M27_HWP=1 builds AnathemaHWP from source: on Linux that needs M27_KEXT_LINUX=1 (and tools/m27/kext/fetch_kernel_headers.py)"
  log "AnathemaHWP ($KEXT_BUILD build)"; kext_build AnathemaHWP
  LAPTOP_ROOTS="$LAPTOP_ROOTS net.summyt.anathema.hwp"; LAPTOP_ARGS="$LAPTOP_ARGS anxhwp=2"
fi

# ---- 4. kext collection (+ the IONDRV timing patch)
# AppleKeyStore, as in anathema-core's kc.rs: the software key bag of a Mac without a Secure Enclave. Without it the
# keychain cannot encrypt a data protection item (0xe00002bc), and routined ends and starts again every 10 s
log "kcbuild (a few minutes)"
O=$S/ext_ovr
# On muxless laptops such as the P1 the 3D controller has no outputs. Matching it
# as a framebuffer can stall WindowServer before login. Other PCs keep the KDK defaults.
VGA_OVERRIDE=()
if [ "${M27_NODGPUFB:-0}" = 1 ]; then
  log "IONDRVSupport: limit PCI framebuffer matches to VGA controllers"
  python3 -I "$P/gen_vga_override.py" "$O/IONDRVSupport.kext" "$KDK273/Extensions/IONDRVSupport.kext"
  VGA_OVERRIDE=(--override "com.apple.iokit.IONDRVSupport=$O/IONDRVSupport.kext")
fi
python3 "$REPO/tools/kcbuild.py" --kernel "$KDK273/Kernels/kernel" \
  --ext "$S/ext_ana" --ext "$KDK273/Extensions" \
  --override com.apple.iokit.CoreAnalyticsFamily="$O/CoreAnalyticsFamily.kext" \
  --override com.apple.iokit.IOGraphicsFamily="$O/IOGraphicsFamily.kext" \
  --override com.apple.iokit.IOAcceleratorFamily2="$O/IOAcceleratorFamily2.kext" --override com.apple.AppleGPUWrangler="$O/AppleGPUWrangler.kext" \
  --override com.apple.AppleGraphicsDeviceControl="$O/AppleGraphicsDeviceControl.kext" --override com.apple.driver.AppleAHCIPort="$O/AppleAHCIPort.kext"  $NET_OVR ${VGA_OVERRIDE[@]+"${VGA_OVERRIDE[@]}"} \
  --strip com.apple.security.AppleImage4:AppleSecurityExtension --strip com.apple.kext.CoreTrust:AppleSecurityExtension \
  --drop-personality com.apple.iokit.IOUSBHostFamily:AppleUSBHostResourcesTypeC --drop-personality com.apple.iokit.IOUSBHostFamily:AppleUSBHostResourcesTypeCBPC \
  --drop-personality com.apple.driver.AppleBusPowerController:AppleBusPowerController \
  --personality-string com.apple.driver.AppleVirtIO:AppleVirtIOInputKeyboard:HIDDefaultBehavior= \
  --personality-string com.apple.driver.AppleVirtIO:AppleVirtIOInputMouse:HIDDefaultBehavior= \
  --personality-string com.apple.driver.AppleVirtIO:AppleVirtIOInputTrackpad:HIDDefaultBehavior= \
  --undefer com.apple.driver.usb.IOUSBHostHIDDevice --undefer com.apple.driver.usb.IOUSBHostHIDDeviceSafeBoot \
  --undefer com.apple.iokit.IOHIDEventDriver --undefer com.apple.iokit.IOHIDEventDriverSafeBoot \
  --drop-lib com.apple.driver.AppleEFINVRAM --drop-lib com.apple.driver.AppleBusPowerController \
  --codeless com.apple.driver.AppleMobileFileIntegrity --base 0xffffff8002000000 --out "$S/xkc_raw.bin" \
  $(cat "$REPO/tools/kc-roots.txt") com.apple.iokit.IOSurface com.apple.iokit.IOAcceleratorFamily2 com.apple.AppleGPUWrangler \
  com.apple.AppleGraphicsDeviceControl net.summyt.anathema.accel $USBMAP_ROOT $AMFI_ROOT $SBX_ROOTS com.apple.driver.AppleKeyStore $ACPI_ROOTS $NET_ROOTS $LAPTOP_ROOTS >"$S/kcbuild.log" 2>&1 || { tail -20 "$S/kcbuild.log" >&2; die "kcbuild failed (log: $S/kcbuild.log)"; }
# a symbol of one of our own kexts that nothing defines is a call to address 0 at run time (seen: a C header without
# extern "C" for a C++ caller), and kcbuild only lists it: stop here (Apple's AMFI entries are expected)
need_resolved "$S/kcbuild.log" "'net\.summyt\." "unresolved symbols in our kexts"
# the trust cache must have come through kextld and kcbuild byte for byte (the kext checks it again at start)
if [ -n "$TC" ]; then
  python3 -I -c 'import sys; k = open(sys.argv[1], "rb").read(); t = open(sys.argv[2], "rb").read(); n = k.count(t); sys.exit(0 if n == 1 else "trust cache found %d times in the kext collection, expected 1" % n)' "$S/xkc_raw.bin" "$TC" ||
    die "the kext collection does not carry the trust cache intact"
  log "trust cache in the collection: $(($(sizef "$TC") - 64)) bytes of entries"
fi
# AnathemaAMFI answers its entitlement question; bound to the stub it would refuse every caller (0xe00002c1)
need_resolved "$S/kcbuild.log" AMFIEntitlementGetBoolEP5ucredPKcPb "AppleKeyStore's entitlement question is unresolved"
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
# the loader refuses a kext collection whose AnathemaAMFI does not take over the AMFI interface (anathema-xboot
# boot_data.rs amfi_pairing, the same text): a stick with one would never start macOS, so none is made
grep -aqF "AnathemaAMFI: takes over the AMFI interface" "$S/xkc.bin" ||
  die "the kext collection has no AnathemaAMFI that takes over the AMFI interface: the loader would refuse this stick"
# the same for the sandbox: xcp3.bin has no stand-in for it any more (boot_data.rs sandbox_pairing, the same text)
grep -aqF 'AnathemaSandbox: policy "Sandbox"' "$S/xkc.bin" ||
  die "the kext collection has no AnathemaSandbox: the loader would refuse this stick"
grep -aqF 'Quarantine policy' "$S/xkc.bin" ||
  die "the kext collection has no Quarantine.kext: the loader would refuse this stick"
for k in com.apple.kext.AppleMatch com.apple.driver.AppleDiskImages2 com.apple.driver.DiskImages; do
  # its own CFBundleIdentifier: as a library of another kext the name stands in a <key>
  grep -aqF "<string>$k</string>" "$S/xkc.bin" || die "the kext collection has no $k"
done

# ---- 5. UEFI loader
if [ -n "$LOADER" ]; then
  log "loader: prebuilt $LOADER"
  cp "$LOADER" "$S/BOOTX64.EFI"
else
  log "anathema-xboot loader"
  CARGO_TARGET_DIR="$S/target" "$REPO/tools/build-loader.sh" --locked >"$S/loader_build.log" 2>&1 \
    || { tail -20 "$S/loader_build.log" >&2; die "loader build failed (log: $S/loader_build.log)"; }
  cp "$S/target/x86_64-unknown-uefi/release/anathema-xboot.efi" "$S/BOOTX64.EFI"
fi

# ---- 6-8. straight copies and small files
cp "$ASSETS/xcp.bin" "$ASSETS/xcp2.bin" "$ASSETS/xcp3.bin" "$S/"
cp "$M27T/debian/xmark-273.bin" "$S/xmark.bin"
# full m27aot crash reports (symbol names, exception text, registers) on the local console: on for these test sticks,
# since whoever boots one wants them; M27_CRASH_DETAIL=0 leaves only the two-line summary. Nothing leaves the machine.
CRASH_ARGS=" m27aot_crash_detail=1"; [ "${M27_CRASH_DETAIL:-1}" = 0 ] && CRASH_ARGS=""
CPU_ARGS=" cpus=1"; [ "${M27_CPUS:-1}" = 0 ] && CPU_ARGS=""
printf '%s' "-v keepsyms=1 debug=0x14e npci=0x3000 dart=0${CPU_ARGS} kt_fixed_zones=200 kt_var_heaps=6 rd=uuid boot-uuid=${BOOT_UUID} ipc_control_port_options=0 serial=3 anxlog=1 dk=0x8001${CRASH_ARGS}${LAPTOP_ARGS}${LIST_ARGS}" >"$S/xargs.txt"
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
