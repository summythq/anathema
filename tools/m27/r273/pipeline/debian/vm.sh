#!/bin/bash
# QEMU/KVM runner for the pipeline (on the QEMU host). One VM at a time: refuses to start if any qemu runs.
#   vm.sh inst NAME   boot the install helper with NAME.inst.img + NAME.target.qcow2 (writable), wait for
#                     "inst: DONE" on the serial console, stop the VM
#   vm.sh boot NAME [SECS]  boot NAME.stick.img + NAME.target.qcow2 (snapshot=on: the target is never modified),
#                     screenshot every 20 s into shots/NAME-boot/, stop after SECS (default 900).
#                     WAKE=1 sends a shift key before each shot, so display sleep is not mistaken for a black desktop
# M27_QEMU_EXTRA adds devices, e.g. HDA audio recorded to a wav file:
#   "-audiodev wav,id=a0,path=$PWD/out.wav -device intel-hda -device hda-duplex,audiodev=a0"
# Needs: qemu-system-x86_64, OVMF (/usr/share/OVMF), socat, pnmtopng; the install helper images
# $HELPER/stick_inst.img and $HELPER/ws_inst.img (default HELPER=~/m27).
# OVMF_CODE / OVMF_VARS: the firmware pair if not Debian's (Arch: /usr/share/edk2/x64/OVMF_{CODE,VARS}.4m.fd);
# CPU: the -cpu model (default host; EPYC-Rome,kvm=on on AMD), MEM (8G), VNC (display number, default 1 = port 5901),
# SMP (processors, default 1; more than one also needs a stick built with M27_CPUS=0).
set -euo pipefail
MODE=$1; N=$2; SECS=${3:-900}
cd "$(dirname "$0")"
# snapshot=on keeps its scratch copy in $TMPDIR (/var/tmp by default, on a root disk that may be nearly full)
export TMPDIR=${M27_TMPDIR:-$PWD/tmp}; mkdir -p "$TMPDIR"
HELPER=${HELPER:-$HOME/m27}
OVMF_CODE=${OVMF_CODE:-/usr/share/OVMF/OVMF_CODE_4M.fd}; OVMF_VARS=${OVMF_VARS:-/usr/share/OVMF/OVMF_VARS_4M.fd}
[ -f "$OVMF_CODE" ] || { OVMF_CODE=/usr/share/edk2/x64/OVMF_CODE.4m.fd; OVMF_VARS=/usr/share/edk2/x64/OVMF_VARS.4m.fd; }   # Arch/Fedora
TAG=$N-$MODE; MON=$PWD/$N.mon; T=$N.target.qcow2
if pgrep -fa "^qemu-system-x86_64 " >/dev/null; then echo "another VM is running:"; pgrep -fa "^qemu-system-x86_64 "; exit 2; fi
[ -f $N.vars.fd ] || cp "$OVMF_VARS" $N.vars.fd
COMMON="-name m27pipe-$TAG -machine q35,accel=kvm -cpu ${CPU:-host} -m ${MEM:-8G} -smp ${SMP:-1} -vga std -display vnc=127.0.0.1:${VNC:-1}
 -monitor unix:$MON,server,nowait -serial file:$TAG.log -no-reboot
 -drive if=pflash,format=raw,readonly=on,file=$OVMF_CODE -drive if=pflash,format=raw,file=$N.vars.fd,snapshot=on
 -device qemu-xhci,id=xhci -device usb-kbd,bus=xhci.0,port=3 -device usb-mouse,bus=xhci.0,port=4 ${M27_QEMU_EXTRA:-}"
mon() { echo "$*" | socat -t3 - UNIX-CONNECT:$MON >/dev/null 2>&1 || true; }
topng() { if command -v pnmtopng >/dev/null; then pnmtopng "$1"; else magick "$1" png:- 2>/dev/null || convert "$1" png:-; fi; }
shot() { mon "screendump /tmp/$TAG.ppm"; sleep 2; [ -s /tmp/$TAG.ppm ] && topng /tmp/$TAG.ppm > "$1" 2>/dev/null || true; }
rm -f $TAG.log
if [ "$MODE" = inst ]; then
	[ -f $N.inst.img ] && [ -f $T ] || { echo "need $N.inst.img and $T"; exit 1; }
	DISKS="-drive file=$HELPER/stick_inst.img,format=raw,if=none,id=stick,snapshot=on -device usb-storage,bus=xhci.0,port=1,drive=stick,bootindex=0
	 -drive file=$HELPER/ws_inst.img,format=raw,if=none,id=root,snapshot=on -device usb-storage,bus=xhci.0,port=2,drive=root
	 -drive file=$N.inst.img,format=raw,if=none,id=inst,snapshot=on,cache=unsafe -device ide-hd,bus=ide.0,drive=inst
	 -drive file=$T,format=qcow2,if=none,id=target,cache=writeback -device ide-hd,bus=ide.1,drive=target"
	qemu-system-x86_64 $COMMON $DISKS > $TAG.err 2>&1 &
	Q=$!
	end=$((SECONDS + ${SECS_INST:-5400})); r=timeout
	while [ $SECONDS -lt $end ]; do
		sleep 10
		if ! kill -0 $Q 2>/dev/null; then r=exited; break; fi
		if grep -aq "^inst: DONE" $TAG.log 2>/dev/null; then r=done; break; fi
	done
	[ $r = done ] && sleep 20   # let the guest's sync settle
	shot shots-$TAG.png
	mon quit; sleep 5; kill $Q 2>/dev/null || true; wait $Q 2>/dev/null || true
	echo "inst: $r"
	grep -a "^inst: \|^apply: ==\|ERROR\|FAIL" $TAG.log | tail -80
	[ $r = done ] && ! grep -aq "^inst: DONE FAIL" $TAG.log
else
	[ -f $N.stick.img ] && [ -f $T ] || { echo "need $N.stick.img and $T"; exit 1; }
	DISKS="-drive file=$N.stick.img,format=raw,if=none,id=stick,snapshot=on -device usb-storage,bus=xhci.0,port=1,drive=stick,bootindex=0
	 -drive file=$T,format=qcow2,if=none,id=target,snapshot=on -device ide-hd,bus=ide.0,drive=target"
	D=shots/$TAG; rm -rf "$D"; mkdir -p "$D"
	qemu-system-x86_64 $COMMON $DISKS > $TAG.err 2>&1 &
	Q=$!
	end=$((SECONDS + SECS)); i=0
	while [ $SECONDS -lt $end ] && kill -0 $Q 2>/dev/null; do
		[ -z "${WAKE:-}" ] || mon sendkey shift   # wake a sleeping display
		sleep 20; shot "$D/$(printf %03d $i).png"; i=$((i + 1))
	done
	shot "$D/end.png"
	mon quit; sleep 5; kill $Q 2>/dev/null || true; wait $Q 2>/dev/null || true
	echo "boot: $i shots in $D, serial $TAG.log ($(wc -l < $TAG.log) lines)"
fi
