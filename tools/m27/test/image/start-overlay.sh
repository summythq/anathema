#!/bin/bash
# Starts an overlay of the disk make-image.sh made, 4096 MB, in the foreground. The disk itself is never written.
# run.sh NAME bash start-overlay.sh IMAGE_DIR WORK_DIR SSH_PORT &     then: ssh -i WORK_DIR/key -p SSH_PORT root@127.0.0.1
# The overlay, the firmware variables, qmp.sock, serial.log and qemu.pid stay in WORK_DIR; a second run goes on with them.
set -euo pipefail
I=$(realpath "${1:?usage: start-overlay.sh IMAGE_DIR WORK_DIR SSH_PORT}"); mkdir -p "${2:?}"; W=$(realpath "$2"); port=${3:?}
[ -f "$W/overlay.qcow2" ] || { qemu-img create -q -f qcow2 -b "$I/disk.raw" -F raw "$W/overlay.qcow2"; cp "$I/vars.fd" "$W/vars.fd"; chmod 600 "$W/vars.fd"; }
rm -f "$W/key"; cp "$I/key" "$W/key"; chmod 600 "$W/key"
exec qemu-system-x86_64 -name "anathema-overlay-$port" -pidfile "$W/qemu.pid" -machine q35,accel=kvm,sata=off -cpu Haswell-noTSX,stepping=3 \
	-m 4096 -smp 4 -vga std -display none \
	-drive if=pflash,format=raw,readonly=on,file=/usr/share/OVMF/OVMF_CODE_4M.fd -drive if=pflash,format=raw,file="$W/vars.fd" \
	-qmp unix:"$W/qmp.sock",server,nowait -serial file:"$W/serial.log" \
	-device qemu-xhci,id=xhci -device usb-kbd,bus=xhci.0 -device usb-tablet,bus=xhci.0 \
	-drive if=none,id=target,format=qcow2,file="$W/overlay.qcow2",discard=unmap,cache=unsafe -device nvme,serial=ANATHEMAE2E01,drive=target,bootindex=0 \
	-audiodev none,id=snd0 -device ich9-intel-hda -device hda-duplex,audiodev=snd0 \
	-netdev user,id=n0,hostfwd=tcp:127.0.0.1:"$port"-:22 -device e1000e,netdev=n0
