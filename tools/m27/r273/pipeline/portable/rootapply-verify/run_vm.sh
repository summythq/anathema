#!/bin/bash
# rootapply-verify on the QEMU host: run the REAL guest/inst.sh + apply.sh on a reduced root (subset_root.py) and dump
# the result to a raw OUT disk. Same flow as debian/vm.sh inst (one VM at a time), plus the OUT disk.
# usage (in the rav work dir, next to rav.main.tar, payload.tar, overlay/signed tars, inst.sh, dump.sh, prep_target.sh,
# assemble_inst.sh): ./run_vm.sh
set -euo pipefail
cd "$(dirname "$0")"; N=rav
export TMPDIR=${M27_TMPDIR:-/mnt/MediaLibrary/m27pipe/tmp}; mkdir -p "$TMPDIR"
HELPER=${HELPER:-$HOME/m27}
if pgrep -f "qemu-system-x86_64 " >/dev/null; then echo "another VM is running:"; pgrep -fa "qemu-system-x86_64 "; exit 2; fi
# inst.sh with the dump spliced in before the payload dir is removed
awk 'index($0, "/bin/rm -rf \"$W\"") == 1 { while ((getline l < "dump.sh") > 0) print l } { print }' inst.sh.orig > inst.sh
grep -q '^vd$' inst.sh
rm -f $N.inst.img $N.main.mb
dd if=$N.main.tar of=$N.inst.img bs=1M seek=1 status=none
./assemble_inst.sh $N
S=$(stat -c %s inst.sh); [ "$S" -lt 524288 ]
dd if=prep_target.sh of=$N.inst.img bs=1024 seek=512 conv=notrunc status=none
# Target: an overlay on blank.target.qcow2, a blank APFS volume M27 made on a Mac like 60-target.sh does
# (diskutil eraseDisk in the helper fails with -69877 "Couldn't open device", so prep_target.sh cannot make it).
[ -f blank.target.qcow2 ] || { echo "run_vm: blank.target.qcow2 missing (see README)"; exit 1; }
rm -f $N.target.qcow2; qemu-img create -q -f qcow2 -b blank.target.qcow2 -F qcow2 $N.target.qcow2
rm -f $N.out.img; truncate -s 1G $N.out.img; printf 'M27OUT01' | dd of=$N.out.img conv=notrunc status=none
[ -f $N.vars.fd ] || cp /usr/share/OVMF/OVMF_VARS_4M.fd $N.vars.fd
# checked again here: assembling takes minutes and another VM may have started meanwhile
if pgrep -f "qemu-system-x86_64 " >/dev/null; then echo "another VM is running:"; pgrep -fa "qemu-system-x86_64 "; exit 2; fi
TAG=$N-inst; MON=$PWD/$N.mon; rm -f $TAG.log
qemu-system-x86_64 -name m27pipe-$TAG -machine q35,accel=kvm -cpu host -m 8G -smp 1 -vga std -display vnc=127.0.0.1:1 \
 -monitor unix:$MON,server,nowait -serial file:$TAG.log -no-reboot \
 -drive if=pflash,format=raw,readonly=on,file=/usr/share/OVMF/OVMF_CODE_4M.fd -drive if=pflash,format=raw,file=$N.vars.fd,snapshot=on \
 -device qemu-xhci,id=xhci -device usb-kbd,bus=xhci.0,port=3 -device usb-mouse,bus=xhci.0,port=4 \
 -drive file=$HELPER/stick_inst.img,format=raw,if=none,id=stick,snapshot=on -device usb-storage,bus=xhci.0,port=1,drive=stick,bootindex=0 \
 -drive file=$HELPER/ws_inst.img,format=raw,if=none,id=root,snapshot=on -device usb-storage,bus=xhci.0,port=2,drive=root \
 -drive file=$N.inst.img,format=raw,if=none,id=inst,snapshot=on,cache=unsafe -device ide-hd,bus=ide.0,drive=inst \
 -drive file=$N.target.qcow2,format=qcow2,if=none,id=target,cache=writeback -device ide-hd,bus=ide.1,drive=target \
 -drive file=$N.out.img,format=raw,if=none,id=out,cache=writeback -device ide-hd,bus=ide.2,drive=out > $TAG.err 2>&1 &
Q=$!
end=$((SECONDS + 5400)); r=timeout
while [ $SECONDS -lt $end ]; do
	sleep 10
	if ! kill -0 $Q 2>/dev/null; then r=exited; break; fi
	if grep -aq "^inst: DONE" $TAG.log 2>/dev/null; then r=done; break; fi
done
[ $r = done ] && sleep 20
echo "quit" | socat -t3 - UNIX-CONNECT:$MON >/dev/null 2>&1 || true; sleep 5; kill $Q 2>/dev/null || true; wait $Q 2>/dev/null || true
echo "inst: $r"
grep -a "^inst: \|^apply: ==\|ERROR\|FAIL" $TAG.log | tail -60
read -r MAG SZ < <(head -c 64 $N.out.img | head -1)
[ "$MAG" = M27OUT01 ] && [ "${SZ:-0}" -gt 0 ] || { echo "no dump on the OUT disk"; exit 1; }
rm -rf guest; mkdir -p guest
dd if=$N.out.img bs=1M skip=1 status=none | head -c "$SZ" | tar -xf - -C guest
ls -la guest/m27dump
