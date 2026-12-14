#!/bin/bash
# Run in a disposable Debian 13 environment. Only ordinary output files are created.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
work=${1:?build.sh NEW_WORK_DIR BUNDLE_DIR}
bundle=${2:?extract the two CI archives into BUNDLE_DIR}
[ "$(id -u)" = 0 ] || { echo "debootstrap requires root" >&2; exit 1; }
mkdir -m 700 -- "$work"
work=$(realpath "$work")
debootstrap --variant=minbase --components=main,non-free-firmware --include=linux-image-amd64,live-boot,initramfs-tools,systemd-sysv,network-manager,wpasupplicant,firmware-realtek,firmware-iwlwifi,ca-certificates,python3,clang-19,lld-19,gdisk,cryptsetup-bin,e2fsprogs,fdisk,less,curl,systemd-timesyncd,kmod,pciutils,iproute2,udev,dbus,dbus-daemon,dbus-system-bus-common,dosfstools,mtools,busybox,zstd,systemd-resolved trixie "$work/root" https://deb.debian.org/debian
exec bash "$here/package.sh" "$work" "$bundle"
