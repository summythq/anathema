#!/bin/bash
# verify_all.sh: one full root-apply verification run on the QEMU host, in the rav work dir.
#   1. freeze private copies of the input tars (the shared ones get rewritten by other pipeline runs; a payload.tar
#      rewritten mid-run gave the guest a truncated payload once)
#   2. host side: payload, base manifest
#   3. guest side: run_vm.sh (real apply.sh in the install helper), when no other VM is running
#   4. root-apply on a fresh tree from the root tars, then compare_tar.py and compare.py
# Inputs: ../../payload.tar ../../fix273.overlay.tar ../../fix273.signed.tar rav.main.tar, ../src (repo with
# target/release/anathema-rootapply built), helperds/Default (from a previous dump's helper_dslocal.tar).
set -u
cd "$(dirname "$0")"
SRC=/mnt/MediaLibrary/m27pipe
log() { echo "verify: $*"; }

# HOST_ONLY=1: skip 1-3 and reuse the frozen inputs, host/payload, host/base.jsonl and guest/m27dump of the last run
# (for iterating on root-apply without another VM run)
if [ "${HOST_ONLY:-}" != 1 ]; then
# 1. wait for the shared payload to settle, then freeze copies
while :; do
	a=$(stat -c %Y $SRC/payload.tar); sleep 120; b=$(stat -c %Y $SRC/payload.tar)
	[ "$a" = "$b" ] && tar -tf $SRC/payload.tar >/dev/null 2>&1 && break
	log "payload.tar still changing or unreadable, waiting"
done
for t in payload.tar:payload.tar fix273.overlay.tar:rav.overlay.tar fix273.signed.tar:rav.signed.tar; do
	rm -f "${t#*:}"; cp "$SRC/${t%%:*}" "${t#*:}.tmp" && mv "${t#*:}.tmp" "${t#*:}"
done
tar -tf payload.tar >/dev/null || { log "frozen payload.tar unreadable"; exit 1; }
log "inputs frozen: $(stat -c %s payload.tar) byte payload"

# 2. host side
[ -d host ] && chmod -R u+rwX host 2>/dev/null; rm -rf host; mkdir -p host/payload
umask 022
tar -xpf payload.tar -C host/payload 2>&1 | tail -2
python3 tar_manifest.py rav.main.tar rav.overlay.tar rav.signed.tar > host/base.jsonl
log "host payload ready ($(wc -l < host/base.jsonl) base manifest lines)"

# 3. guest side, one VM at a time
for i in $(seq 1 60); do
	while pgrep -f '^qemu-syste[m]' >/dev/null; do sleep 20; done
	sleep 30; pgrep -f '^qemu-syste[m]' >/dev/null && continue
	./run_vm.sh > run_vm.out 2>&1
	grep -q "another VM is running" run_vm.out || break
done
tail -5 run_vm.out
grep -a "inst: DONE" run_vm.out | grep -q FAIL && { log "guest run failed"; exit 1; }
fi
[ -f guest/m27dump/target.tar ] || { log "no guest dump"; exit 1; }

# 4. root-apply and compare
# a fresh extraction, not cp -a: the root has unreadable entries (0111 binaries, a 0600 dslocal dir) that root-apply
# itself must cope with
[ -d host/tree ] && chmod -R u+rwX host/tree; rm -rf host/tree; mkdir -p host/tree
for t in rav.main.tar rav.overlay.tar rav.signed.tar; do
	tar -xf $t -C host/tree --no-same-permissions --no-same-owner 2>&1 | tail -2
done
../src/target/release/anathema-rootapply host/tree host/payload --manifest host/apply.jsonl \
	--base-manifest host/base.jsonl --dslocal-src helperds/Default > host/rootapply.log 2>&1 || { tail -5 host/rootapply.log; exit 1; }
tail -1 host/rootapply.log
python3 compare_tar.py guest/m27dump/target.tar host/tree host/base.jsonl host/apply.jsonl > cmp_tar.txt 2>&1
python3 compare.py guest/m27dump host/tree host/base.jsonl host/apply.jsonl > cmp_full.txt 2>&1
tail -1 cmp_tar.txt; tail -1 cmp_full.txt
