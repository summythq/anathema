#!/bin/bash
# Interactive QEMU runner for the companion test (on the QEMU host, in $DEBDIR). Unlike vm.sh boot, the stick and the
# target are WRITABLE (NAME.* are this test's own copies, mk.sh), so an update written to the ESP survives a restart.
# Run the VM itself under the shared slot: ~/m27/bin/slot <owner> run.sh start NAME
#   run.sh start NAME      boot (foreground until the VM exits; -no-reboot, so a guest restart ends it)
#   run.sh shot NAME FILE  screenshot to FILE (png)
#   run.sh click NAME X Y  move the usb-tablet to X,Y (1280x800) and left-click
#   run.sh key NAME KEYS   HMP sendkey (e.g. ret, shift, meta_l-q)
#   run.sh type NAME TEXT  type plain lowercase text and digits
#   run.sh stop NAME
set -euo pipefail
MODE=$1; N=$2
cd "${DEBDIR:-/mnt/MediaLibrary/m27pipe}"
MON=$PWD/$N.mon; QMP=$PWD/$N.qmp
mon() { echo "$*" | socat -t3 - UNIX-CONNECT:"$MON" > /dev/null 2>&1 || true; }
qmp() {
	python3 - "$QMP" "$1" <<'EOF'
import json, socket, sys
s = socket.socket(socket.AF_UNIX); s.connect(sys.argv[1]); f = s.makefile("rw")
def cmd(c):
    f.write(json.dumps(c) + "\n"); f.flush()
    while True:
        r = json.loads(f.readline())
        if "return" in r or "error" in r: return r
f.readline(); cmd({"execute": "qmp_capabilities"}); print(cmd(json.loads(sys.argv[2])))
EOF
}
case $MODE in
start)
	OVMF_CODE=${OVMF_CODE:-/usr/share/OVMF/OVMF_CODE_4M.fd}; OVMF_VARS=${OVMF_VARS:-/usr/share/OVMF/OVMF_VARS_4M.fd}
	[ -f "$N.vars.fd" ] || cp "$OVMF_VARS" "$N.vars.fd"
	export TMPDIR=$PWD/tmp; mkdir -p "$TMPDIR"
	exec qemu-system-x86_64 -name "m27pipe-$N-comp" -machine q35,accel=kvm -cpu "${CPU:-host}" -m "${MEM:-6G}" -smp "${SMP:-1}" -vga std \
		-display vnc=127.0.0.1:"${VNC:-1}" -monitor unix:"$MON",server,nowait -qmp unix:"$QMP",server,nowait \
		-serial file:"$N-comp.log" -no-reboot \
		-drive if=pflash,format=raw,readonly=on,file="$OVMF_CODE" -drive if=pflash,format=raw,file="$N.vars.fd" \
		-device qemu-xhci,id=xhci -device usb-kbd,bus=xhci.0,port=3 -device usb-tablet,bus=xhci.0,port=4 \
		-drive file="$N.stick.img",format=raw,if=none,id=stick -device usb-storage,bus=xhci.0,port=1,drive=stick,bootindex=0 \
		-drive file="$N.target.qcow2",format=qcow2,if=none,id=target,cache=writeback -device ide-hd,bus=ide.0,drive=target \
		${M27_QEMU_EXTRA:-} ;;
shot)
	mon "screendump /tmp/$N-comp.ppm"; sleep 2; pnmtopng "/tmp/$N-comp.ppm" > "$3" ;;
click)
	X=$3; Y=$4
	qmp "{\"execute\":\"input-send-event\",\"arguments\":{\"events\":[{\"type\":\"abs\",\"data\":{\"axis\":\"x\",\"value\":$((X * 32767 / 1279))}},{\"type\":\"abs\",\"data\":{\"axis\":\"y\",\"value\":$((Y * 32767 / 799))}}]}}" > /dev/null
	# QMP btn events get lost on m27; the HMP monitor's mouse_button reaches WindowServer
	sleep 0.5; mon "mouse_button 1"; sleep 0.3; mon "mouse_button 0" ;;
key) mon "sendkey $3" ;;
type)
	t=$3; for ((i = 0; i < ${#t}; i++)); do ch=${t:i:1}; case $ch in ' ') k=spc;; '.') k=dot;; '-') k=minus;; '/') k=slash;; *) k=$ch;; esac; mon "sendkey $k"; sleep 0.15; done ;;
stop) mon quit ;;
*) echo "usage: run.sh start|shot|click|key|type|stop NAME ..."; exit 2 ;;
esac
