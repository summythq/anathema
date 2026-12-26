#!/bin/bash
# 70-stick.sh: build the boot stick (a 200 MiB FAT32 ESP image) for the 27.3 target on this Mac.
#   inputs : KDK M27_KDK_BUILD (builds.conf) under $KDK_DIR, $WORK/target_uuid (written by an earlier step)
#   outputs: $WORK/stick/{xkernel,xkc.bin,BOOTX64.EFI,xcp*.bin,xmark.bin,xargs.txt,xpatch-amd,stick.img}
#   env    : M27_NET=1 adds Ethernet (M27_WIFI=native|intel adds the AX200 Wi-Fi driver), M27_HDA=1 onboard HDA audio, M27_FB=1 the AnathemaFB framebuffer
#            (all experimental, see step 4). M27_CPUS=0 leaves cpus=1 out of the boot-args (every processor starts)
# Rerunnable: every product is rebuilt (the loader and AnathemaAccel builds are incremental).
set -euo pipefail
. "$(dirname "$0")/config.sh"
need_kexts

S=$WORK/stick
ASSETS=$REPO/crates/anathema-setup/assets
IMG_BYTES=209715200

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
require_target_kdk
LIST_ARGS=$(stick_list_args)
[ -f "$WORK/target_uuid" ] || die "missing $WORK/target_uuid (the target volume's boot UUID, written by an earlier pipeline step)"
BOOT_UUID=$(head -n1 "$WORK/target_uuid" | tr -d '[:space:]')
[ -n "$BOOT_UUID" ] || die "$WORK/target_uuid is empty"
for f in "$REPO/tools/kcbuild.py" "$REPO/tools/kc-roots.txt" "$M27T/kpatch_csvalid.py" "$M27T/debian/xmark-273.bin" \
         "$ASSETS/xcp.bin" "$ASSETS/xcp2.bin" "$ASSETS/xcp3.bin"; do [ -f "$f" ] || die "missing repo file $f"; done
command -v xcrun >/dev/null || die "xcode command line tools needed (AnathemaAccel and hdiutil build)"
case " $(cd "$REPO" && rustup target list --installed 2>/dev/null | tr '\n' ' ') " in *" x86_64-unknown-uefi "*) ;; *) die "rust target missing: rustup target add x86_64-unknown-uefi";; esac
mkdir -p "$S"

# ---- 1. xkernel: the 27.3 kernel with the CoreTrust/csvalid patch
log "xkernel"
python3 "$M27T/kpatch_csvalid.py" "$KDK273/Kernels/kernel" "$S/xkernel" >/dev/null

# ---- 2. kext overrides (copyClientEntitlement import renamed)
log "kext overrides"
rm -rf "$S/ext_ovr"
python3 -I "$P/gen_kext_overrides.py" "$S/ext_ovr" "$KDK273/Extensions" "$KDK273/Extensions" IOGraphicsFamily AppleGPUWrangler AppleGraphicsDeviceControl IOAcceleratorFamily2 CoreAnalyticsFamily IONetworkingFamily IOAudioFamily >/dev/null
# AppleAHCIPort also matches Intel SATA controllers in RAID mode (8086:2822/2826/282a), common on real PCs
python3 -I "$P/gen_ahci_override.py" "$S/ext_ovr/AppleAHCIPort.kext" "$KDK273/Extensions/AppleAHCIPort.kext" >/dev/null

# ---- 3. AnathemaAccel (built in a copy so the repo stays clean)
log "AnathemaAccel"
rm -rf "$S/shared"; cp -R "$M27T/kext/shared" "$S/shared"   # the kext copies next to it include ../shared/*.h
rm -rf "$S/accel_src" "$S/ext_ana"
cp -R "$M27T/kext/AnathemaAccel" "$S/accel_src"
(cd "$S/accel_src" && bash ./build.sh) >"$S/accel_build.log" 2>&1 || { tail -20 "$S/accel_build.log" >&2; die "AnathemaAccel build failed (log: $S/accel_build.log)"; }
mkdir -p "$S/ext_ana"
cp -R "$S/accel_src/AnathemaAccel.kext" "$S/ext_ana/"
# AnathemaUSBMap: points each xHCI at the loader's USB port map (IODeviceTree:/anathema-usb), see kext/AnathemaUSBMap
rm -rf "$S/usbmap_src"
cp -R "$M27T/kext/AnathemaUSBMap" "$S/usbmap_src"
(cd "$S/usbmap_src" && bash ./build.sh) >"$S/usbmap_build.log" 2>&1 || { tail -20 "$S/usbmap_build.log" >&2; die "AnathemaUSBMap build failed (log: $S/usbmap_build.log)"; }
cp -R "$S/usbmap_src/AnathemaUSBMap.kext" "$S/ext_ana/"

# ---- 4. kext collection (+ the IONDRV timing patch)
# M27_NET=1 (experimental, off by default): add Apple's networking stack, its x86 PCI Ethernet drivers
# AppleEthernetRL (Realtek RTL8125 2.5GbE), AppleEthernetAquantiaAqtion
# (Aquantia AQC107/AQC113 10GbE), AppleBCM5701Ethernet (Broadcom 57762-57766), plus USB Ethernet: AppleUSBECM (any CDC-ECM
# dongle, e.g. many RTL8153 ones) and the ASIX AX88772/AX88178 driver. Proven in QEMU: usb-net (CDC-ECM) reaches
# the internet (with the NECP and netdetect daemons from guest/apply.sh and the lockdown-mode loader patch). The others link
# with no new unresolved symbols but are untested.
# IONetworkingFamily gets the entitlement shim (gen_kext_overrides.py): the AMFI stand-in answers NULL to every
# entitlement lookup, so configd could not open IONetworkStack and never named en0.
NET_ROOTS=; NET_OVR=
if [ "${M27_NET:-0}" = 1 ]; then
  NET_ROOTS="com.apple.iokit.IONetworkingFamily com.apple.driver.AppleEthernetRL com.apple.driver.usb.cdc.ecm com.apple.driver.usb.ethernet.asix com.apple.driver.AppleEthernetAquantiaAqtion com.apple.iokit.AppleBCM5701Ethernet com.apple.driver.AppleVirtIO"
  # USB CDC devices (bDeviceClass 2) and the ECM control interface are IOMatchDefer, which never fires on m27
  NET_OVR="--override com.apple.iokit.IONetworkingFamily=$S/ext_ovr/IONetworkingFamily.kext --undefer com.apple.driver.usb.cdc --undefer com.apple.driver.usb.cdc.ecm"
  # onboard Intel PCH LAN (I217/I218/I219) and the 82574L: Anathema's own driver (kext/AnathemaGbE), built from source.
  # Proven on QEMU's e1000e (82574L); the PCH paths have not run on hardware yet.
  log "AnathemaGbE"
  rm -rf "$S/gbe_src"
  cp -R "$M27T/kext/AnathemaGbE" "$S/gbe_src"
  (cd "$S/gbe_src" && bash ./build.sh) >"$S/gbe_build.log" 2>&1 || { tail -20 "$S/gbe_build.log" >&2; die "AnathemaGbE build failed (log: $S/gbe_build.log)"; }
  cp -R "$S/gbe_src/AnathemaGbE.kext" "$S/ext_ana/"
  NET_ROOTS="$NET_ROOTS net.summyt.anathema.gbe"
  # onboard Realtek RTL8111/8168 has no Apple driver: Mieze's GPLv2 driver, built from pinned sources
  # (kext/thirdparty-net/build.sh). Off by default (no third-party kexts in Anathema builds); M27_NET_3P=1 adds it.
  if [ "${M27_NET_3P:-0}" = 1 ]; then
    log "third-party Ethernet driver (RealtekRTL8111)"
    bash "$M27T/kext/thirdparty-net/build.sh" "$S/net3p" >"$S/net3p_build.log" 2>&1 || { tail -20 "$S/net3p_build.log" >&2; die "third-party Ethernet build failed (log: $S/net3p_build.log)"; }
    cp -R "$S/net3p/RealtekRTL8111.kext" "$S/ext_ana/"
    NET_ROOTS="$NET_ROOTS com.insanelymac.RealtekRTL8111"
  fi
fi
# M27_AUDIO=1 (experimental, off by default): USB Audio class devices (headsets, DACs, interfaces) through Apple's
# AppleUSBAudio + usbaudiod. Its personalities are IOMatchDefer (never fires on m27), and IOUSBHostFamily
# needs gen_usbhost_override.py so 27's usbaudiod can allocate its stream buffers. Proven in QEMU (usb-audio on a
# USB2 port below 8: the xHCI driver only makes 15 ports): afplay output reaches the host. No HDA (onboard) driver.
if [ "${M27_AUDIO:-0}" = 1 ]; then
  python3 -I "$P/gen_usbhost_override.py" "$S/ext_ovr/IOUSBHostFamily.kext" "$KDK273/Extensions/IOUSBHostFamily.kext" >/dev/null
  NET_ROOTS="$NET_ROOTS com.apple.driver.AppleUSBAudio"
  NET_OVR="$NET_OVR --override com.apple.iokit.IOUSBHostFamily=$S/ext_ovr/IOUSBHostFamily.kext --undefer com.apple.driver.AppleUSBAudio"
fi
# only 27.3's own x86_64 kexts (from KDK M27_KDK_BUILD): no Tahoe KDK. The 9 Intel platform kexts 27.3 no longer ships are
# not linked at all (NO_TAHOE.md).
# M27_HDA=1 (experimental, off by default): onboard audio through Anathema's own HDA driver (kext/AnathemaHDA,
# see its README). 27 ships no AppleHDA. IOAudioFamily comes from the 27.3 KDK.
if [ "${M27_HDA:-0}" = 1 ]; then
  log "AnathemaHDA"
  rm -rf "$S/hda_src"
  cp -R "$M27T/kext/AnathemaHDA" "$S/hda_src"
  (cd "$S/hda_src" && bash ./build.sh) >"$S/hda_build.log" 2>&1 || { tail -20 "$S/hda_build.log" >&2; die "AnathemaHDA build failed (log: $S/hda_build.log)"; }
  cp -R "$S/hda_src/AnathemaHDA.kext" "$S/ext_ana/"
  NET_ROOTS="$NET_ROOTS net.summyt.anathema.hda"
  NET_OVR="$NET_OVR --override com.apple.iokit.IOAudioFamily=$S/ext_ovr/IOAudioFamily.kext"
fi
# M27_FB=1 (experimental, off by default): AnathemaFB, our own IOFramebuffer for Intel Gen7.5/Gen9 display
# engines (and QEMU stdvga for testing), plus boot-arg anfb=$M27_ANFB (default 3: take over, scaled modes).
FB_ROOTS=; FB_ARGS=
if [ "${M27_FB:-0}" = 1 ]; then
  log "AnathemaFB"
  rm -rf "$S/fb_src"; cp -R "$M27T/kext/AnathemaFB" "$S/fb_src"
  (cd "$S/fb_src" && bash ./build.sh) >"$S/fb_build.log" 2>&1 || { tail -20 "$S/fb_build.log" >&2; die "AnathemaFB build failed (log: $S/fb_build.log)"; }
  cp -R "$S/fb_src/AnathemaFB.kext" "$S/ext_ana/"
  FB_ROOTS=net.summyt.anathema.fb; FB_ARGS=" anfb=${M27_ANFB:-3}"
fi
# M27_WIFI (experimental, needs M27_NET=1; tested only on emulated cards in QEMU, no real card yet): an Intel Wi-Fi 6
# driver (AX200, AX210, and the integrated AX201/AX101/AX203/AX211), built from source. Intel's firmware is embedded at build time
# and never committed: unless IWL_FW names one iwlwifi-*.ucode, drivers/wifi/fetch_firmware.py downloads the pinned
# linux-firmware files for all those chips and Intel's licence into $WORK/fw (hashes checked); the driver picks the
# file by chip, and the licence is copied next to the stick (Intel requires it with the firmware).
#   native: AnxWiFi80211, a real macOS Wi-Fi interface (IO80211Family), so System Settings scans and joins
#   intel (or 1): AnathemaWiFi, the same chip code behind a plain Ethernet interface; the network comes from boot-args
#           (anxwifi_ssid=, anxwifi_psk=) or the net.anxwifi.* sysctls. Boot-args are plain text on the stick and
#           readable by every local user, so anxwifi_psk exposes the Wi-Fi password (sudo sysctl -w net.anxwifi.psk=...
#           after boot does not); anxwifi_ctl_anybody=1 lets any local user join, leave, power and re-MAC the card.
#           It is the bring-up and fallback driver.
case ${M27_WIFI:-0} in
  0|"") ;;
  native|intel|1)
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
    if [ "$M27_WIFI" = native ]; then W=AnxWiFi80211; else W=AnathemaWiFi; fi
    log "$W"
    rm -rf "$S/wifi_src"; cp -R "$M27T/kext/$W" "$S/wifi_src"
    (cd "$S/wifi_src" && ANX_INTEL_SRC=$M27T/kext/AnathemaWiFi bash ./build.sh) >"$S/wifi_build.log" 2>&1 ||
      { tail -20 "$S/wifi_build.log" >&2; die "$W build failed (log: $S/wifi_build.log)"; }
    cp -R "$S/wifi_src/$W.kext" "$S/ext_ana/"
    if [ "$M27_WIFI" = native ]; then
      NET_ROOTS="$NET_ROOTS com.apple.iokit.IOSkywalkFamily com.apple.driver.corecapture com.apple.iokit.IO80211Family net.summyt.anathema.io80211"
      # pinned to the 27.3 KDK: the --ext order below would otherwise pick the Tahoe copies (no Tahoe rule)
      for k in IO80211Family IOSkywalkFamily; do
        NET_OVR="$NET_OVR --override com.apple.iokit.$k=$KDK273/Extensions/$k.kext"
      done
      NET_OVR="$NET_OVR --override com.apple.driver.corecapture=$KDK273/Extensions/corecapture.kext"
    else
      NET_ROOTS="$NET_ROOTS net.summyt.anathema.wifi"
    fi ;;
  *) die "M27_WIFI must be native or intel, not '$M27_WIFI'" ;;
esac

# M27_WIFI_3P=1 (experimental, needs M27_NET=1; third-party GPLv2 driver, never in the default assets):
# AirPort_RTW89, a port of Linux's rtw89 driver for Realtek PCIe Wi-Fi cards (RTL8851B/8852A/8852B/8852BTE/8852C/
# 8922A/8922D, including the RTL8852BE-VT 10ec:b520 of this PC). Only the core kext is built: it presents a plain
# Ethernet interface (no IO80211Family UI), so join a network from the boot-args rtw89_ssid=NAME and optional
# rtw89_psk=PASSPHRASE (RTW89_SSID / RTW89_PSK are passed through here; they are plain text on the stick and readable
# with sysctl kern.bootargs). Realtek's firmware is fetched at the pinned linux-firmware commit and embedded, with
# its licence next to the stick. The driver and its source patches live in kext/thirdparty-wifi (see NOTICE.md).
RTW89_ARGS=
if [ "${M27_WIFI_3P:-0}" = 1 ]; then
  [ "${M27_NET:-0}" = 1 ] || die "M27_WIFI_3P needs M27_NET=1 (AirPort_RTW89 sits on IONetworkingFamily)"
  if [ -z "${RTW89_FW_DIR:-}" ]; then
    log "Realtek rtw89 Wi-Fi firmware (linux-firmware, pinned)"
    python3 -I "$M27T/drivers/wifi/fetch_firmware_rtw89.py" "$WORK/fw/rtw89" >&2 || die "Realtek firmware download failed (or set RTW89_FW_DIR=path)"
    RTW89_FW_DIR=$WORK/fw/rtw89
  fi
  [ -f "$RTW89_FW_DIR/LICENCE.rtlwifi_firmware.txt" ] || die "RTW89_FW_DIR=$RTW89_FW_DIR lacks LICENCE.rtlwifi_firmware.txt (run drivers/wifi/fetch_firmware_rtw89.py)"
  export RTW89_FW_DIR
  log "AirPort_RTW89 (third-party GPLv2, core Ethernet-fallback kext)"
  bash "$M27T/kext/thirdparty-wifi/build.sh" "$S/wifi3p" >"$S/wifi3p_build.log" 2>&1 ||
    { tail -20 "$S/wifi3p_build.log" >&2; die "AirPort_RTW89 build failed (log: $S/wifi3p_build.log)"; }
  cp -R "$S/wifi3p/AirPort_RTW89.kext" "$S/ext_ana/"
  cp "$S/wifi3p/LICENCE.rtlwifi_firmware.txt" "$S/LICENCE.rtlwifi_firmware.txt"
  cp "$S/wifi3p/NOTICE.rtw89.md" "$S/NOTICE.rtw89.md"
  NET_ROOTS="$NET_ROOTS com.rtw89.driver"
  if [ -n "${RTW89_SSID:-}" ]; then
    case "$RTW89_SSID" in *[[:space:]]*) die "RTW89_SSID must not contain whitespace: XNU boot-args cannot carry it (join with rtw89ctl after boot instead)";; esac
    RTW89_ARGS=" rtw89_ssid=$RTW89_SSID"
    if [ -n "${RTW89_PSK:-}" ]; then
      case "$RTW89_PSK" in *[[:space:]]*) die "RTW89_PSK must not contain whitespace: XNU boot-args cannot carry it (join with rtw89ctl after boot instead)";; esac
      RTW89_ARGS="$RTW89_ARGS rtw89_psk=$RTW89_PSK"
      log "warning: rtw89_psk puts the Wi-Fi password in plain text on the stick (readable through sysctl kern.bootargs)"
    fi
  elif [ -n "${RTW89_PSK:-}" ]; then
    die "RTW89_PSK needs RTW89_SSID for the rtw89_ssid= boot-arg"
  fi
fi
# A laptop's own keyboard and touchpad, in by default (M27_INPUT=0 leaves them out): PS/2 (kext/AnathemaPS2) and HID over
# I2C (kext/AnathemaI2CHID), with the AMD GPIO controller of AMD laptops (kext/AnathemaAMDGPIO). They look for their
# devices in ACPI and touch nothing without them. M27_LAPTOP=1 (experimental, off by default) adds ACPI battery, AC, lid,
# backlight and embedded controller (kext/AnathemaPlatform), and boot-arg anacpi_events=1, which gives it the firmware's
# ACPI events (Notify()); without it it polls. It also adds AMD's hardware P-states (kext/AnathemaCPPC, boot-arg
# anxcppc=0 turns it off).
LAPTOP_ARGS= INPUT_KEXTS=
[ "${M27_INPUT:-1}" != 1 ] || INPUT_KEXTS="AnathemaPS2 AnathemaI2CHID AnathemaAMDGPIO"
if [ "${M27_LAPTOP:-0}" = 1 ]; then INPUT_KEXTS="$INPUT_KEXTS AnathemaPlatform AnathemaCPPC" LAPTOP_ARGS=" anacpi_events=1"; fi
if [ -n "$INPUT_KEXTS" ]; then
  cp -R "$M27T/kext/shared" "$S/"
  for k in $INPUT_KEXTS; do
    [ -d "$M27T/kext/$k" ] || continue
    log "$k"
    rm -rf "$S/${k}_src"
    cp -R "$M27T/kext/$k" "$S/${k}_src"
    (cd "$S/${k}_src" && bash ./build.sh) >"$S/${k}_build.log" 2>&1 || { tail -20 "$S/${k}_build.log" >&2; die "$k build failed (log: $S/${k}_build.log)"; }
    cp -R "$S/${k}_src/$k.kext" "$S/ext_ana/"
    NET_ROOTS="$NET_ROOTS $(/usr/libexec/PlistBuddy -c "Print CFBundleIdentifier" "$S/ext_ana/$k.kext/Contents/Info.plist")"
  done
fi
# --drop-personality: AppleUSBHostResourcesTypeC(BPC) and AppleBusPowerController wait for an Apple SMC or the Apple
# /product node (TypeC probe: 5 s for nameMatching("product") on every boot, and every USB port start waits for an
# AppleUSBHostResources). The plain AppleUSBHostResources takes over. The installer (anathema-setup) drops the same three.
# only 27.3's own x86_64 kexts (from KDK M27_KDK_BUILD): no Tahoe KDK. The 9 Intel platform kexts 27.3 no longer ships are
# not linked at all (NO_TAHOE.md). apfs and IOUSBHostFamily still list two of them as libraries: --drop-lib.
# the platform driver: 27.3 has no x86 AppleACPIPlatform/APIC/RTC, ours replaces them (kext/AnathemaACPIPlatform,
# with Intel's ACPICA under its BSD licence, see THIRD_PARTY.md)
log "AnathemaACPIPlatform"
rm -rf "$S/acpi_src"
cp -R "$M27T/kext/AnathemaACPIPlatform" "$S/acpi_src"
(cd "$S/acpi_src" && bash ./build.sh) >"$S/acpi_build.log" 2>&1 || { grep -m10 error: "$S/acpi_build.log" >&2; die "AnathemaACPIPlatform build failed (log: $S/acpi_build.log)"; }
cp -R "$S/acpi_src/AnathemaACPIPlatform.kext" "$S/ext_ana/"
NET_ROOTS="$NET_ROOTS com.apple.iokit.IOACPIFamily net.summyt.anathema.acpi"

# AnathemaAMFI (kext/AnathemaAMFI): takes over the kernel's AMFI interface (the entitlement answers), dyld's launch
# policy and the trust cache query (call 0x5f), as in 70-stick-portable.sh. The loader refuses a kext collection without
# it (boot_data.rs amfi_pairing). The trust cache from step 81 ($WORK/trustcache.bin) is compiled in when it is for this
# volume; without one nothing is marked platform (M27_TRUST_CACHE=0 only: see stick_list_args in config.sh).
[ "${M27_AMFI_POLICY:-1}" = 1 ] || die "M27_AMFI_POLICY=0: without AnathemaAMFI nothing answers the kernel's entitlement queries, and the loader refuses such a kext collection"
TC=
if [ "$M27_TRUST_CACHE" = 1 ]; then
  TC=$WORK/trustcache.bin
  "$(media_bin)" trust-cache-info "$TC" --uuid "$BOOT_UUID" >&2 || die "$TC does not belong to volume $BOOT_UUID (run step 81 again, or M27_TRUST_CACHE=0)"
  log "AnathemaAMFI with the trust cache of volume $BOOT_UUID"
else
  log "AnathemaAMFI without a trust cache (M27_TRUST_CACHE=0): call 0x5f answers 0 for every cdhash"
fi
rm -rf "$S/amfi_src"
cp -R "$M27T/kext/AnathemaAMFI" "$S/amfi_src"
(cd "$S/amfi_src" && ANX_TRUST_CACHE=$TC bash ./build.sh) >"$S/amfi_build.log" 2>&1 || { tail -20 "$S/amfi_build.log" >&2; die "AnathemaAMFI build failed (log: $S/amfi_build.log)"; }
cp -R "$S/amfi_src/AnathemaAMFI.kext" "$S/ext_ana/"

# AppleKeyStore, as in anathema-core's kc.rs: the software key bag of a Mac without a Secure Enclave. Without it the
# keychain cannot encrypt a data protection item (0xe00002bc), and routined ends and starts again every 10 s
log "kcbuild (a few minutes)"
O=$S/ext_ovr
python3 "$REPO/tools/kcbuild.py" --kernel "$KDK273/Kernels/kernel" \
  --ext "$S/ext_ana" --ext "$KDK273/Extensions" \
  --drop-lib com.apple.driver.AppleEFINVRAM --drop-lib com.apple.driver.AppleBusPowerController \
  --override com.apple.iokit.CoreAnalyticsFamily="$O/CoreAnalyticsFamily.kext" \
  --override com.apple.iokit.IOGraphicsFamily="$O/IOGraphicsFamily.kext" \
  --override com.apple.iokit.IOAcceleratorFamily2="$O/IOAcceleratorFamily2.kext" --override com.apple.AppleGPUWrangler="$O/AppleGPUWrangler.kext" \
  --override com.apple.AppleGraphicsDeviceControl="$O/AppleGraphicsDeviceControl.kext" --override com.apple.driver.AppleAHCIPort="$O/AppleAHCIPort.kext" $NET_OVR \
  --strip com.apple.security.AppleImage4:AppleSecurityExtension --strip com.apple.kext.CoreTrust:AppleSecurityExtension \
  --drop-personality com.apple.iokit.IOUSBHostFamily:AppleUSBHostResourcesTypeC --drop-personality com.apple.iokit.IOUSBHostFamily:AppleUSBHostResourcesTypeCBPC \
  --undefer com.apple.driver.usb.IOUSBHostHIDDevice --undefer com.apple.driver.usb.IOUSBHostHIDDeviceSafeBoot \
  --undefer com.apple.iokit.IOHIDEventDriver --undefer com.apple.iokit.IOHIDEventDriverSafeBoot \
  --drop-lib com.apple.driver.AppleEFINVRAM --drop-lib com.apple.driver.AppleBusPowerController \
  --codeless com.apple.driver.AppleMobileFileIntegrity --base 0xffffff8002000000 --out "$S/xkc_raw.bin" \
  $(cat "$REPO/tools/kc-roots.txt") com.apple.iokit.IOSurface com.apple.iokit.IOAcceleratorFamily2 com.apple.AppleGPUWrangler \
  com.apple.AppleGraphicsDeviceControl net.summyt.anathema.accel net.summyt.anathema.usbmap net.summyt.anathema.amfi com.apple.driver.AppleKeyStore $NET_ROOTS $FB_ROOTS >"$S/kcbuild.log" 2>&1 || { tail -20 "$S/kcbuild.log" >&2; die "kcbuild failed (log: $S/kcbuild.log)"; }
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

# ---- 5. UEFI loader
log "anathema-xboot loader"
CARGO_TARGET_DIR="$S/target" "$REPO/tools/build-loader.sh" --locked >"$S/loader_build.log" 2>&1 \
  || { tail -20 "$S/loader_build.log" >&2; die "loader build failed (log: $S/loader_build.log)"; }
cp "$S/target/x86_64-unknown-uefi/release/anathema-xboot.efi" "$S/BOOTX64.EFI"

# ---- 6-8. straight copies and small files
cp "$ASSETS/xcp.bin" "$ASSETS/xcp2.bin" "$ASSETS/xcp3.bin" "$S/"
cp "$M27T/debian/xmark-273.bin" "$S/xmark.bin"
# full m27aot crash reports (symbol names, exception text, registers) on the local console: on for these test sticks,
# since whoever boots one wants them; M27_CRASH_DETAIL=0 leaves only the two-line summary. Nothing leaves the machine.
CRASH_ARGS=" m27aot_crash_detail=1"; [ "${M27_CRASH_DETAIL:-1}" = 0 ] && CRASH_ARGS=""
CPU_ARGS=" cpus=1"; [ "${M27_CPUS:-1}" = 0 ] && CPU_ARGS=""
printf '%s' "-v keepsyms=1 debug=0x14e npci=0x3000 dart=0${CPU_ARGS} kt_fixed_zones=200 kt_var_heaps=6 rd=uuid boot-uuid=${BOOT_UUID} ipc_control_port_options=0 serial=3 anxlog=1 dk=0x8001${FB_ARGS}${CRASH_ARGS}${LAPTOP_ARGS}${RTW89_ARGS}${LIST_ARGS}" >"$S/xargs.txt"
printf '1' >"$S/xpatch-amd"

# ---- 9. the stick image: 200 MiB FAT32 superfloppy
log "stick.img"
rm -f "$S/stick.img" "$S/stick.dmg"
hdiutil create -quiet -size 200m -fs "MS-DOS FAT32" -volname ESP -layout NONE "$S/stick.dmg" >/dev/null
MNT=$(hdiutil attach -nobrowse "$S/stick.dmg" 2>/dev/null | awk '/\/Volumes\//{sub(/^.*\/Volumes/,"/Volumes"); print; exit}')
[ -n "$MNT" ] || die "hdiutil attach failed"
detach() { [ -n "${MNT:-}" ] && hdiutil detach -quiet "$MNT" 2>/dev/null || true; MNT=; }
trap detach EXIT
mkdir -p "$MNT/EFI/BOOT" "$MNT/anathema"
cp "$S/BOOTX64.EFI" "$MNT/EFI/BOOT/BOOTX64.EFI"
for f in xkernel xkc.bin xcp.bin xcp2.bin xcp3.bin xmark.bin xargs.txt xpatch-amd; do cp "$S/$f" "$MNT/anathema/$f"; done
sync
# verify what the filesystem holds before detaching
bad=0
cmp -s "$S/BOOTX64.EFI" "$MNT/EFI/BOOT/BOOTX64.EFI" || bad=1
for f in "${NAMES[@]}"; do [ "$f" = BOOTX64.EFI ] || cmp -s "$S/$f" "$MNT/anathema/$f" || bad=1; done
detach; trap - EXIT
mv "$S/stick.dmg" "$S/stick.img"
[ "$bad" = 0 ] || die "stick.img contents differ from the inputs"
[ "$(stat -f %z "$S/stick.img")" = "$IMG_BYTES" ] || die "stick.img is $(stat -f %z "$S/stick.img") bytes, expected $IMG_BYTES"
head -c 128 "$S/stick.img" | strings | grep -q FAT32 || log "warning: stick.img does not look FAT32"

# ---- 10. summary
echo
printf '%-14s %-34s %-34s %s\n' file md5 known-good result
for f in "${NAMES[@]}"; do
  m=$(md5 -q "$S/$f"); k=$(known "$f")
  if [ "$k" = - ]; then r=n/a; elif [ "$m" = "$k" ]; then r=same; else r=DIFF; log "warning: $f differs from the known-good stick"; fi
  printf '%-14s %-34s %-34s %s\n' "$f" "$m" "$k" "$r"
done
echo "stick image: $S/stick.img ($IMG_BYTES bytes)"
