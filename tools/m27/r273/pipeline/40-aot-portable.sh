#!/bin/bash
# Step 40 without Apple tools (Linux build host): the same arm64e -> x86_64 recompiles as 40-aot.sh (aot_targets.txt), with the same
# outputs ($WORK/aot/<flattened path>.x86 signed ad hoc with the input's identifier and entitlements, $WORK/aot/list.tsv, the
# MenuBarAgent bundle resources), but no codesign, lipo, ld or Mac /System:
#   - the arm64e inputs come from SRC_ROOT, an extracted 27.3 system tree laid out like / on a Mac
#     ($SRC_ROOT/System/Library/CoreServices/Dock.app/...). Default $WORK/root27.
#   - m27aot runs with --portable: clang compiles the lifted code without an SDK, the runtime objects are the
#     prebuilt ones in $AOT_RT_OBJS (default $WORK/prebuilt/rt; made once by `m27aot --build-rt DIR`, on macOS or with
#     --sdkfree on Linux, see aot/rt/sdkfree/README), the objects are merged and signed by m27aot itself.
#   - entitlements and identifier are read by m27aot from the input's signature (--dump-ents, --dump-ident), and the
#     "thin x86_64" check is m27aot --arch, instead of `codesign -d` and `lipo -archs`.
# Needs: bash, tar, find, cargo (or M27AOT=path of a built m27aot), clang >= 17 (M27AOT_CC selects one). Runs on macOS too.
set -euo pipefail
# what this builds may run on another PC: never FMA3, whatever the environment says
export M27AOT_X86_FMA=0
. "$(dirname "$0")/config.sh"
: "${SRC_ROOT:=$WORK/root27}"
: "${AOT_RT_OBJS:=$WORK/prebuilt/rt}"
AJOBS=${AOT_JOBS:-$(nproc 2>/dev/null || sysctl -n hw.ncpu 2>/dev/null || echo "$JOBS")}
O=$WORK/aot; mkdir -p "$O"
[ -d "$SRC_ROOT/System/Library/CoreServices" ] || die "SRC_ROOT=$SRC_ROOT is not an extracted 27.3 system tree (no System/Library/CoreServices)"
for f in aot_rt.c.o aot_abi.c.o aot_x86.s.o; do
	[ -f "$AOT_RT_OBJS/$f" ] || die "missing prebuilt runtime object $AOT_RT_OBJS/$f (m27aot --build-rt $AOT_RT_OBJS [--sdkfree], see $AOT_DIR/rt/sdkfree/README)"
done
if [ -n "${M27AOT:-}" ]; then
	AOT=$M27AOT
else
	command -v cargo > /dev/null || die "set M27AOT to a built m27aot, or install cargo (rustup, rustc >= 1.75)"
	log "building m27aot ($AOT_DIR)"
	( cd "$AOT_DIR" && CARGO_TARGET_DIR=$WORK/aot-target cargo build --release -q )
	AOT=$WORK/aot-target/release/m27aot
fi
[ -x "$AOT" ] || die "no m27aot at $AOT"
CS=System/Library/CoreServices
ARM_CACHE=$SRC_ROOT/System/Volumes/Preboot/Cryptexes/OS/System/Library/dyld/dyld_shared_cache_arm64e
# the targets: aot_targets.txt (shared with build_root.py, which puts no Tahoe stand-in at these paths)
TARGETS=(); while IFS= read -r l; do case $l in ''|'#'*) ;; *) TARGETS+=("$l");; esac; done < "$P/aot_targets.txt"
bootlog_targets "$SRC_ROOT"
# outputs signed with the other M27AOT_KEEP_REQS setting (config.sh) are out of date: their requirements set differs.
# Outputs from before the setting existed carry no designated requirement; they are kept (the trust cache lists them
# by cdhash all the same) with a warning, and the stamp is written only once nothing unstamped is reused.
SIGNING="keep_reqs=$M27AOT_KEEP_REQS"; OLD_SIGNING=$(cat "$O/.signing" 2>/dev/null || true); UNSTAMPED=0
[ -z "$OLD_SIGNING" ] || [ "$OLD_SIGNING" = "$SIGNING" ] || log "aot: outputs were signed with $OLD_SIGNING, now $SIGNING: rebuilding them"
: > "$O/list.tsv.tmp"
for rel in "${TARGETS[@]}"; do
	n=$(printf %s "$rel" | tr -c 'A-Za-z0-9._-' _); src=$SRC_ROOT/$rel
	E=()
	if [ ! -f "$src" ]; then  # a framework that is only in the arm64e cache
		src=$O/$n.arm64e; E=(--name "${rel##*/}" --ident "${rel##*/}")
		[ "$src" -nt "$ARM_CACHE" ] || python3 "$AOT_DIR/dsc_normalize.py" "/$rel" "$src" "$ARM_CACHE" >&2 || die "neither SRC_ROOT nor its arm64e cache has $rel"
	fi
	if [ -f "$O/$n.x86" ] && [ "$O/$n.x86" -nt "$AOT" ] && [ "$O/$n.x86" -nt "$src" ] && [ "$O/$n.x86" -nt "$AOT_RT_OBJS/rt.stamp" ] \
		&& { [ -z "$OLD_SIGNING" ] || [ "$OLD_SIGNING" = "$SIGNING" ]; }; then
		log "aot $n: up to date"
		[ -n "$OLD_SIGNING" ] || UNSTAMPED=1
	else
		log "aot $n"
		"$AOT" --dump-ents "$src" > "$O/$n.ents" 2>/dev/null || true
		[ -s "$O/$n.ents" ] && E+=(--entitlements "$O/$n.ents")
		rm -rf "$O/$n.work"
		"$AOT" "$src" -o "$O/$n.x86.tmp" --work "$O/$n.work" --jobs "$AJOBS" --portable --rt-objs "$AOT_RT_OBJS" ${E[@]+"${E[@]}"} > "$O/$n.log" 2>&1 \
			|| { tail -20 "$O/$n.log"; die "m27aot failed for $n (log $O/$n.log)"; }
		mv -f "$O/$n.x86.tmp" "$O/$n.x86"
		rm -rf "$O/$n.work"
	fi
	[ "$("$AOT" --arch "$O/$n.x86")" = x86_64 ] || die "$n.x86 is not thin x86_64"
	printf '%s\t%s\n' "$rel" "$n.x86" >> "$O/list.tsv.tmp"
done
mv "$O/list.tsv.tmp" "$O/list.tsv"
if [ "$UNSTAMPED" = 0 ]; then echo "$SIGNING" > "$O/.signing"
elif [ "$M27AOT_KEEP_REQS" = 1 ]; then log "aot: warning: outputs from before M27AOT_KEEP_REQS carry no Apple designated requirement (delete $O/*.x86 to rebuild them with it)"; fi
# weaken what the x86 dyld cache the root ships lacks (importcheck.py); it re-signs through the portable codesign shim
SRC_ROOT=$SRC_ROOT M27AOT=$AOT PATH="$P/portable/bin:$PATH" python3 "$M27T/importcheck.py" aot "$O" > "$O/importcheck.log" 2> "$O/importcheck.err" \
	|| { cat "$O/importcheck.err" >&2; die "importcheck failed"; }
cat "$O/importcheck.err" >&2
# MenuBarAgent.app resources (Info.plist, PkgInfo, Assets.car, loctables, version.plist): from SRC_ROOT, as is
[ -d "$SRC_ROOT/$CS/MenuBarAgent.app" ] || die "missing in SRC_ROOT: $CS/MenuBarAgent.app"
rm -rf "$O/MenuBarAgent.app"; mkdir -p "$O/MenuBarAgent.app"
( cd "$SRC_ROOT/$CS/MenuBarAgent.app" && find . -type f ! -path ./Contents/MacOS/MenuBarAgent ! -path './Contents/_CodeSignature/*' -print0 \
	| tar -cf - --null -T - ) | tar -xf - -C "$O/MenuBarAgent.app"
log "aot: $(wc -l < "$O/list.tsv") binaries in $O"
