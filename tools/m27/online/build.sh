#!/bin/bash
# Run as root in a disposable Debian 13 environment. Only ordinary output files are created.
# usage: build.sh NEW_WORK_DIR BUNDLE.tar.gz TOOLS_DIR (tools.sh makes it)
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
work=${1:?build.sh NEW_WORK_DIR BUNDLE_DIR}
bundle=${2:?anathema-beta1-linux-x86_64.tar.gz (the release bundle)}
tools=${3:?the folder tools.sh made}
[ "$(id -u)" = 0 ] || { echo "debootstrap requires root" >&2; exit 1; }
mkdir -m 700 -- "$work"
work=$(realpath "$work")
debootstrap --variant=minbase --components=main,non-free-firmware --include=linux-image-amd64,live-boot,initramfs-tools,systemd-sysv,network-manager,wpasupplicant,firmware-linux-nonfree,firmware-realtek,firmware-iwlwifi,firmware-atheros,firmware-brcm80211,firmware-misc-nonfree,firmware-mediatek,firmware-bnx2,firmware-bnx2x,amd64-microcode,wireless-regdb,iw,rfkill,usbutils,usb-modeswitch,usbmuxd,efibootmgr,ca-certificates,python3,clang-19,lld-19,gdisk,cryptsetup-bin,e2fsprogs,fdisk,less,curl,systemd-timesyncd,kmod,pciutils,iproute2,udev,dbus,dbus-daemon,dbus-system-bus-common,dosfstools,mtools,busybox,zstd,systemd-resolved trixie "$work/root" https://deb.debian.org/debian
exec bash "$here/package.sh" "$work" "$bundle" "$tools"
