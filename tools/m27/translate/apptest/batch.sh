#!/usr/bin/env bash
# batch.sh TOKEN... : prepare, translate on the host, run in the test machine, classify; one app after another.
#
# env (see README.md): LAB, M, ANTHEM_WORK, ANTHEM_QEMU, VMSLOT; optional RESET_EVERY (20), KEEP (tokens whose
# files stay for reproduction), MIN_FREE_GB (120), MODE (host|guest|both), JOBS (4).
# The machine must be up (labvm.sh up). It is reset every RESET_EVERY apps and after a void run (the guest
# panicked or rebooted); a void run is tried once more after the reset. Downloads go one at a time with a pause.
# Each app's download, unpacked copy and translation are deleted after its run unless it is in KEEP.
# Before a host-translated app goes to the guest, verify.py proves it holds no x86 code m27aot did not write;
# runapp.py checks the installed bundle again in the guest. An app that fails is never launched.
set -uo pipefail
H=$(cd "$(dirname "$0")" && pwd)
: "${LAB:?}" "${M:?}" "${ANTHEM_WORK:?}" "${VMSLOT:?}"
RESET_EVERY=${RESET_EVERY:-20} MIN_FREE_GB=${MIN_FREE_GB:-120} MODE=${MODE:-host} JOBS=${JOBS:-4} NICE=${NICE:-15}
export TMPDIR=$LAB/tmp
mkdir -p "$TMPDIR"
n=0
log() { echo "[$(date +%H:%M:%S)] $*" | tee -a "$LAB/batch.log"; }

for t in "$@"; do
	free=$(df -BG --output=avail "$LAB" | tail -1 | tr -dc 0-9)
	if [ "$free" -lt "$MIN_FREE_GB" ]; then log "stop: only ${free} GB free"; break; fi
	if [ -f "$LAB/pause" ]; then log "pause file present; stopping before $t"; break; fi
	log "== $t"
	if ! nice -n 19 python3 -I "$H/prepare.py" "$LAB" "$t" 2>&1 | tee -a "$LAB/batch.log"; then log "$t: prepare failed"; fi
	sleep 5   # be polite to the download host
	kind=$(python3 -I -c "import json,sys; print(json.load(open(sys.argv[1])).get('kind'))" "$LAB/out/$t/meta.json" 2>/dev/null)
	case $kind in arm64-only|universal-thinned) ;; *) log "$t: $kind, not run"; rm -rf "$LAB/apps/$t"; continue ;; esac
	for mode in $( [ "$MODE" = both ] && echo "host guest" || echo "$MODE"); do
		if [ "$mode" = host ]; then
			python3 -I "$H/translate_host.py" "$LAB" "$t" --jobs "$JOBS" --nice "$NICE" --m27aot "${M27AOT:-$LAB/bin/m27aot}" 2>&1 | tee -a "$LAB/batch.log"
			main_ok=$(python3 -I -c "import json,sys; print(json.load(open(sys.argv[1]))['main_ok'])" "$LAB/out/$t/translate.json")
			[ "$main_ok" = True ] || { log "$t: main executable did not translate"; continue; }
			# the x86 proof before anything goes to the guest: no developer x86 code may be run
			python3 -I "$H/verify.py" "$LAB" "$t" 2>&1 | tee -a "$LAB/batch.log"
			[ "${PIPESTATUS[0]}" = 0 ] || { log "$t: invalid test (x86 code not from m27aot), not run"; continue; }
		fi
		for try in 1 2; do
			bash "$H/labvm.sh" nice "$M"
			python3 -I "$H/runapp.py" "$LAB" "$t" --mode "$mode" 2>&1 | tee -a "$LAB/batch.log"
			rc=${PIPESTATUS[0]}
			ws_ok=$(timeout 60 anthem adb "$M" 'ps -axo comm | grep -c "/WindowServer$"' 2>/dev/null | tail -1)
			if [ "$rc" = 3 ] || [ "${ws_ok:-0}" = 0 ]; then
				rd=$LAB/out/$t/run; [ "$mode" = guest ] && rd=$LAB/out/$t/run-guest
				[ -d "$rd" ] && mv "$rd" "$rd-void-$(date +%H%M%S)"
				log "$t: void run (guest panic/reboot or no WindowServer), resetting"; bash "$H/labvm.sh" reset "$M" | tee -a "$LAB/batch.log"; n=0
				continue
			fi
			break
		done
	done
	n=$((n + 1))
	python3 -I "$H/classify.py" "$LAB" > /dev/null
	[ "$MODE" = host ] || python3 -I "$H/classify.py" "$LAB" --run run-guest > /dev/null
	outcome=$(python3 -I -c "import json,sys; print(json.load(open(sys.argv[1]))['outcome'])" "$LAB/out/$t/result.json" 2>/dev/null)
	log "$t: $(python3 -I -c "import json,sys; r=json.load(open(sys.argv[1])); print(r['outcome'], '|', r['signature'][:150])" "$LAB/out/$t/result.json" 2>/dev/null)"
	# the untranslated (thinned) copy stays for reruns with later m27aot builds, whatever the outcome (an app that
	# runs now is still a regression test), up to KEEP_MAX_MB per app; translations can be redone from it
	sz=$(du -sm "$LAB/apps/$t/thin" 2>/dev/null | cut -f1)
	case " ${KEEP:-} " in *" $t "*) keep=1 ;; *) keep=0 ;; esac
	if [ "$keep" = 0 ] && [ "${sz:-999999}" -lt "${KEEP_MAX_MB:-60}" ]; then keep=1; fi
	rm -rf "$LAB/dl/$t" "$LAB/apps/$t/test" "$LAB/apps/$t/orig"
	if [ "$keep" = 1 ]; then log "$t: thinned copy kept in apps/$t/thin"; else rm -rf "$LAB/apps/$t"; fi
	if [ "$n" -ge "$RESET_EVERY" ]; then log "reset after $n apps"; bash "$H/labvm.sh" reset "$M" | tee -a "$LAB/batch.log"; n=0; fi
done
log "batch done"
