#!/bin/bash
# On the QEMU host, in $DEBDIR: make NAME.* (a writable overlay of BASE's target, a writable copy of its stick, and
# NAME.inst.img for `vm.sh inst NAME`) holding $DEBDIR/$COMP.companion.tar (45-companion.sh) plus the comptest probe.
#   mk.sh NAME COMP [BASE=full4]
# BASE.target.qcow2 is only ever read. KEEP=1: see below. Delete NAME.* when done.
set -euo pipefail
N=$1; COMP=$2; BASE=${3:-full4}
H=$(cd "$(dirname "$0")" && pwd)
cd "${DEBDIR:-/mnt/MediaLibrary/m27pipe}"
[ -f "$COMP.companion.tar" ] || { echo "no $COMP.companion.tar (run 45-companion.sh)"; exit 1; }
S=$(mktemp -d); trap 'rm -rf "$S"' EXIT
# KEEP=1 lays the files over NAME's existing target and stick (a booted overlay boots much faster the second time)
if [ "${KEEP:-}" = 1 ] && [ -f "$N.target.qcow2" ]; then
	rm -f "$N.inst.img"
else
	rm -f "$N.target.qcow2" "$N.inst.img" "$N.vars.fd" "$N.stick.img"
	qemu-img create -q -f qcow2 -b "$BASE.target.qcow2" -F qcow2 "$N.target.qcow2"
	cp "$BASE.stick.img" "$N.stick.img"
fi
mkdir -p "$S/root/usr/local/bin" "$S/root/Library/LaunchDaemons"
cp "$H/comptest.sh" "$S/root/usr/local/bin/"; cp "$H/com.anathema.comptest.plist" "$S/root/Library/LaunchDaemons/"
# the companion tar first (owners and modes from 45), then the probe on top
cp "$COMP.companion.tar" "$S/all.tar"
tar -C "$S/root" --owner=0 --group=0 -rf "$S/all.tar" ./usr/local/bin/comptest.sh ./Library/LaunchDaemons/com.anathema.comptest.plist
LEN=$(( ($(stat -c %s "$S/all.tar") + 1048575) / 1048576 ))
sed "s/@LEN@/$LEN/" "$H/inst.sh" > "$S/inst.sh"
truncate -s $(( (LEN + 1) * 1048576 )) "$N.inst.img"
dd if="$S/inst.sh" of="$N.inst.img" conv=notrunc status=none
dd if="$S/all.tar" of="$N.inst.img" bs=1M seek=1 conv=notrunc status=none
ls -la "$N".*
