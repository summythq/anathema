#!/usr/bin/env bash
# labvm.sh up|down|reset|ready|nice MACHINE: the app-test machine, under a slot of the shared VM slot script.
#
# The machine is an Anthem desktop machine made from a --test-vm --test-autologin build (adb as root, the user
# logged in). Its stick runs with snapshot=on, so `down` throws away everything the apps did: `reset` is a down
# and an up. QEMU runs at nice 0 (the host is someone's desktop; the guest must still get its time slices).
#
# env: ANTHEM_WORK (the machine's work folder), ANTHEM_QEMU, VMSLOT (path to vmslot.sh), SLOT_CARD (who holds it)
set -euo pipefail
: "${ANTHEM_WORK:?set ANTHEM_WORK}" "${VMSLOT:?set VMSLOT to the vm slot script}"
CARD=${SLOT_CARD:-arm64-apptest}
M=${2:?usage: labvm.sh up|down|reset|ready MACHINE}
SF=$ANTHEM_WORK/slot.$M

ready() { # adb answers and the user's desktop (Dock, Finder) runs
	anthem wait "$M" adb --timeout 900 >/dev/null || return 1
	local s=$(date +%s)
	while [ $(( $(date +%s) - s )) -lt 600 ]; do
		p=$(timeout 60 anthem adb "$M" 'ps -axo comm' 2>/dev/null || true)
		if echo "$p" | grep -q '/Dock$' && echo "$p" | grep -q '/Finder$'; then return 0; fi
		sleep 10
	done
	return 1
}

up() {
	S=$(timeout 1800 "$VMSLOT" take "$CARD") || { echo "no vm slot" >&2; exit 1; }
	anthem start "$M" >/dev/null || { "$VMSLOT" release "$S"; exit 1; }
	"$VMSLOT" bind "$S" anthem "$ANTHEM_WORK" "$M"; echo "$S" > "$SF"
	sleep 3
	renice0
	t0=$(date +%s)
	if ready; then renice0; echo "$M up in $S, desktop after $(( $(date +%s) - t0 )) s"; else echo "$M: no desktop" >&2; exit 1; fi
}

renice0() { # ananicy-cpp gives qemu-system-x86 nice 9 (Heavy_CPU); starved vcpus trip the kernel's 70 ms lock spin limit
	local q
	for q in $(pgrep -f "^${ANTHEM_QEMU:-qemu-system-x86_64} -name anthem: $M "); do
		# lowering a nice value someone else raised needs privilege: sudo without a prompt, if allowed
		for t in /proc/$q/task/*; do
			renice -n 0 -p "${t##*/}" >/dev/null 2>&1 || sudo -n renice -n 0 -p "${t##*/}" >/dev/null 2>&1 || true
		done
	done
}

down() {
	anthem stop "$M" >/dev/null 2>&1 || true
	anthem wait "$M" off --timeout 120 >/dev/null 2>&1 || true
	if [ -f "$SF" ]; then "$VMSLOT" release "$(cat "$SF")"; rm -f "$SF"; fi
	echo "$M down"
}

case $1 in
up) up ;;
down) down ;;
reset) down; up ;;
ready) ready && echo ready ;;
nice) renice0 ;;
*) echo "usage: labvm.sh up|down|reset|ready MACHINE" >&2; exit 2 ;;
esac
