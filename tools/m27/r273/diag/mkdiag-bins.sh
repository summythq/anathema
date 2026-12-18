#!/bin/bash
# on debian-lan: like mkdiag.sh, but the stage dir $1 also has bins/<root relative path> (rebuilt m27aot outputs) and
# relist.txt (their paths); they are laid over the BASE ($2) target by the inst helper (inst.sh chowns them)
set -euo pipefail
S=$1; BASE=${2:-full5}
cd /mnt/MediaLibrary/m27pipe
rm -f diag.target.qcow2 diag.inst.img diag.vars.fd
qemu-img create -q -f qcow2 -b $BASE.target.qcow2 -F qcow2 diag.target.qcow2
rm -rf "${S:?}/root"; mkdir -p "$S/root/usr/local/bin" "$S/root/Library/LaunchDaemons"
cp -R "$S/bins/." "$S/root/"
cp "$S/icdiag.sh" "$S/relist.txt" "$S/root/usr/local/bin/"; cp "$S/com.anathema.icdiag.plist" "$S/root/Library/LaunchDaemons/"
tar -C "$S/root" -cf "$S/diag.tar" .
LEN=$(( ($(stat -c %s "$S/diag.tar") + 1048575) / 1048576 ))
sed "s/@LEN@/$LEN/" "$S/inst.sh" > "$S/inst.sh.out"
truncate -s $(( (LEN + 1) * 1048576 )) diag.inst.img
dd if="$S/inst.sh.out" of=diag.inst.img conv=notrunc status=none
dd if="$S/diag.tar" of=diag.inst.img bs=1M seek=1 conv=notrunc status=none
cp $BASE.stick.img diag.stick.img
ls -la diag.*
