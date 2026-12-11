#!/bin/bash
# build_stick.sh (Linux): fix-usb pass on an overlay of the installed pipeline target, then make_stick.sh.
#   build_stick.sh --target T.qcow2 --loader-dir DIR --boot-uuid UUID --fix-vm-stick S.img --fix-vm-root R.img \
#                  [--fix-img fix-usb/out/fix-usb.img] [--out OUT_DIR]
# The fix VM is the pipeline's helper VM (its loader stick + root image, see pipeline/mk_helper*.sh): it boots with
# fix-usb.img (fix.sh + pay.tar) on ide0 and the target on ide1, applies pay/apply.sh to the target root and prints
# "fix: DONE" on the serial console. The target image itself is never written (an overlay is used).
# Output: OUT_DIR/stick.img (raw, write it with write_stick.sh). Log: OUT_DIR/status.  Needs: qemu-system-x86_64 (kvm), OVMF.
set -u
here=$(cd "$(dirname "$0")" && pwd)
TARGET= LOADER= UUID= FSTICK= FROOT= FIX=$here/fix-usb/out/fix-usb.img OUT=$PWD/stick-out
OVMF_CODE=${OVMF_CODE:-/usr/share/OVMF/OVMF_CODE_4M.fd} OVMF_VARS=${OVMF_VARS:-/usr/share/OVMF/OVMF_VARS_4M.fd}
while [ $# -gt 0 ]; do
  case $1 in
    --target) TARGET=$2; shift 2 ;; --loader-dir) LOADER=$2; shift 2 ;; --boot-uuid) UUID=$2; shift 2 ;;
    --fix-vm-stick) FSTICK=$2; shift 2 ;; --fix-vm-root) FROOT=$2; shift 2 ;; --fix-img) FIX=$2; shift 2 ;;
    --out) OUT=$2; shift 2 ;; *) echo "unknown argument: $1" >&2; exit 2 ;;
  esac
done
for v in TARGET LOADER UUID FSTICK FROOT; do [ -n "${!v}" ] || { echo "missing --$(echo $v | tr A-Z a-z)" >&2; exit 2; }; done
for f in "$TARGET" "$FSTICK" "$FROOT" "$FIX" "$OVMF_CODE" "$OVMF_VARS"; do [ -f "$f" ] || { echo "not found: $f" >&2; exit 1; }; done
[ -d "$LOADER" ] || { echo "not found: $LOADER" >&2; exit 1; }
mkdir -p "$OUT"; ST=$OUT/status
log() { echo "$* $(date +%T)" | tee -a "$ST"; }
rm -f "$OUT/t.qcow2" "$OUT/stick.img"
cp "$OVMF_VARS" "$OUT/vars.fd"
qemu-img create -q -f qcow2 -F qcow2 -b "$(realpath "$TARGET")" "$OUT/t.qcow2" || { log "ERR overlay"; exit 1; }
log "fix pass start (fix-usb md5 $(md5sum < "$FIX" | cut -c1-8))"
: > "$OUT/fix.log"
timeout 900 qemu-system-x86_64 -name anathema-buildstick -machine q35,accel=kvm -cpu host -m 8G -smp 1 -vga std -display none \
  -serial file:"$OUT/fix.log" -no-reboot \
  -drive if=pflash,format=raw,readonly=on,file="$OVMF_CODE" -drive if=pflash,format=raw,file="$OUT/vars.fd" \
  -device qemu-xhci,id=xhci -device usb-kbd,bus=xhci.0,port=3 \
  -drive file="$FSTICK",format=raw,if=none,id=stick,snapshot=on -device usb-storage,bus=xhci.0,port=1,drive=stick,bootindex=0 \
  -drive file="$FROOT",format=raw,if=none,id=root,snapshot=on -device usb-storage,bus=xhci.0,port=2,drive=root \
  -drive file="$FIX",format=raw,if=none,id=inst,snapshot=on -device ide-hd,bus=ide.0,drive=inst \
  -drive file="$OUT/t.qcow2",format=qcow2,if=none,id=target,cache=unsafe -device ide-hd,bus=ide.1,drive=target > "$OUT/fix.err" 2>&1 &
QP=$!
for i in $(seq 1 170); do sleep 5; grep -aq "^fix: DONE" "$OUT/fix.log" 2>/dev/null && break; kill -0 $QP 2>/dev/null || break; done
sleep 10; kill $QP 2>/dev/null; wait
grep -a "^fix:" "$OUT/fix.log" | tail -4 | tee -a "$ST"
grep -aq "^fix: DONE" "$OUT/fix.log" || { log "ERR fix pass did not finish (see $OUT/fix.log)"; exit 1; }
log "make_stick (boot-uuid $UUID, loader $LOADER)"
timeout 1800 "$here/make_stick.sh" --boot-uuid "$UUID" --loader-dir "$LOADER" --out "$OUT/stick.img" "$OUT/t.qcow2" > "$OUT/mk.log" 2>&1
rc=$?; log "make_stick exit $rc"; tail -3 "$OUT/mk.log" | tee -a "$ST"
[ "$rc" = 0 ] && [ -f "$OUT/stick.img" ] || { log "ERR no stick"; exit 1; }
rm -f "$OUT/t.qcow2"
log "OK $OUT/stick.img $(stat -c %s "$OUT/stick.img") bytes"
