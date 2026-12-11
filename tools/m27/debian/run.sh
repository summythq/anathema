#!/bin/bash
# usage: run.sh inst|boot tag [secs]   (KVM, headless: VNC on :1, monitor on unix socket, serial to tag.log)
cd ~/m27
MODE=$1; TAG=$2; SECS=${3:-900}
[ -f vars.fd ] || cp /usr/share/OVMF/OVMF_VARS_4M.fd vars.fd
COMMON="-name anathema-$TAG -machine q35,accel=kvm -cpu ${CPU:-host} -m 8G -smp ${SMP:-1} -vga std -display vnc=127.0.0.1:1 -monitor unix:$HOME/m27/mon.sock,server,nowait -serial file:$TAG.log -no-reboot
 -drive if=pflash,format=raw,readonly=on,file=/usr/share/OVMF/OVMF_CODE_4M.fd -drive if=pflash,format=raw,file=vars.fd,snapshot=on
 -device qemu-xhci,id=xhci -device usb-kbd,bus=xhci.0,port=3 -device usb-mouse,bus=xhci.0,port=4"
if [ "$MODE" = tahoe ]; then
  DISKS="-drive file=${TSTICK:-stick_inst.img},format=raw,if=none,id=stick,snapshot=on -device usb-storage,bus=xhci.0,port=1,drive=stick,bootindex=0 -drive file=ws_inst.img,format=raw,if=none,id=root,snapshot=on -device usb-storage,bus=xhci.0,port=2,drive=root"
elif [ "$MODE" = inst ]; then
  DISKS="-drive file=${TSTICK:-stick_inst.img},format=raw,if=none,id=stick,snapshot=on -device usb-storage,bus=xhci.0,port=1,drive=stick,bootindex=0
   -drive file=ws_inst.img,format=raw,if=none,id=root,snapshot=on -device usb-storage,bus=xhci.0,port=2,drive=root
   -drive file=${INST:-inst.img},format=raw,if=none,id=inst,snapshot=on,cache=unsafe -device ide-hd,bus=ide.0,drive=inst
   -drive file=target.qcow2,format=qcow2,if=none,id=target,cache=unsafe -device ide-hd,bus=ide.1,drive=target"
else
  DISKS="-drive file=stick_m27.img,format=raw,if=none,id=stick,snapshot=on -device usb-storage,bus=xhci.0,port=1,drive=stick,bootindex=0
   -drive file=target.qcow2,format=qcow2,if=none,id=target,snapshot=${SNAP:-on} -device ide-hd,bus=ide.0,drive=target"
fi
rm -f $TAG.log
timeout $SECS qemu-system-x86_64 $EXTRA $COMMON $DISKS > $TAG.err 2>&1
echo "exit $?" >> $TAG.err
