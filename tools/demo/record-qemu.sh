#!/usr/bin/env bash
# Boot a stick (and optionally a target disk) from power-on and record it with vmrec.py.
# Images are opened with snapshot=on, so nothing is written to them. WRITABLE=1 writes to them and lets the
# guest restart (for update runs: use copies you made for this). FOLLOW=1 keeps reading SCRIPT until `end`.
#
#   slot <owner> record-qemu.sh SCRIPT OUTDIR STICK.img [TARGET.qcow2]
#   vmrec.py --render OUTDIR          # afterwards, outside the slot
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
script=$1 out=$2 stick=$3 target=${4:-}
run=$(mktemp -d /tmp/vmrec.XXXXXX)

snap=,snapshot=on reboot=-no-reboot
# WRITABLE copies are throwaway, so skipping flushes is safe and much faster on a spinning disk
if [ "${WRITABLE:-0}" = 1 ]; then snap=,cache=unsafe reboot=; fi
disks=(-drive "file=$stick,format=raw,if=none,id=stick$snap"
       -device usb-storage,bus=xhci.0,port=1,drive=stick,bootindex=0)
if [ -n "$target" ]; then
    disks+=(-drive "file=$target,format=qcow2,if=none,id=target$snap"
            -device ide-hd,bus=ide.0,drive=target)
fi
vars=${VARS:-/usr/share/OVMF/OVMF_VARS_4M.fd}
cp "$vars" "$run/vars.fd"
mkdir -p "$out"

qemu-system-x86_64 -S -name demo-record -machine q35,accel=kvm -cpu host -m "${MEM:-8G}" -smp "${SMP:-4}" \
    -vga std -display "vnc=unix:$run/vnc.sock" -qmp "unix:$run/qmp.sock,server,nowait" \
    -monitor "unix:$run/mon.sock,server,nowait" -serial "file:$out/serial.log" $reboot \
    -drive if=pflash,format=raw,readonly=on,file=/usr/share/OVMF/OVMF_CODE_4M.fd \
    -drive "if=pflash,format=raw,file=$run/vars.fd" \
    -device qemu-xhci,id=xhci -device usb-kbd,bus=xhci.0,port=3 -device usb-tablet,bus=xhci.0,port=4 \
    "${disks[@]}" 2>"$out/qemu.err" &
qemu=$!
# only ever stop the VM this script started
trap 'kill "$qemu" 2>/dev/null || true; rm -rf "$run"' EXIT

python3 "$here/vmrec.py" --vnc "$run/vnc.sock" --qmp "$run/qmp.sock" --script "$script" --out "$out" ${FOLLOW:+--follow}
