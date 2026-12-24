#!/bin/bash
# Step 40: recompile the arm64e-only 27.3 binaries in aot_targets.txt with m27aot (arm64e -> x86_64).
# Inputs: this Mac's own /System (27.3, the arm64e Mach-Os), the m27aot source tree ($AOT_DIR).
# Output: $WORK/aot/<path with / as _>.x86 (signed ad hoc with the input's identifier and entitlements), $WORK/aot/list.tsv
# (target path <TAB> file), and the MenuBarAgent bundle resources (the x86 system has no MenuBarAgent.app at all).
# The builds are then checked against the x86 dyld cache the root ships (importcheck.py): a dylib or symbol it lacks is
# made weak and the build re-signed, so dyld still starts the binary ($WORK/aot/importcheck.log has each one).
set -euo pipefail
# what this builds may run on another PC: never FMA3, whatever the environment says
export M27AOT_X86_FMA=0
. "$(dirname "$0")/config.sh"
O=$WORK/aot; mkdir -p "$O"
log "building m27aot ($AOT_DIR)"
( cd "$AOT_DIR" && CARGO_TARGET_DIR=$WORK/aot-target cargo build --release -q )
AOT=$WORK/aot-target/release/m27aot
CS=System/Library/CoreServices
# the targets: aot_targets.txt (shared with build_root.py, which puts no Tahoe stand-in at these paths)
TARGETS=(); while IFS= read -r l; do case $l in ''|'#'*) ;; *) TARGETS+=("$l");; esac; done < "$P/aot_targets.txt"
bootlog_targets /
: > "$O/list.tsv.tmp"
for rel in "${TARGETS[@]}"; do
	n=$(printf %s "$rel" | tr -c 'A-Za-z0-9._-' _); src=/$rel
	E=()
	if [ ! -f "$src" ]; then  # a framework that is only in this Mac's arm64e cache
		src=$O/$n.arm64e; E=(--name "${rel##*/}" --ident "${rel##*/}")
		python3 "$AOT_DIR/dsc_normalize.py" "/$rel" "$src" >&2 || die "neither this Mac nor its arm64e cache has $rel"
	fi
	if [ -f "$O/$n.x86" ] && [ "$O/$n.x86" -nt "$AOT" ] && [ "$O/$n.x86" -nt "$src" ]; then
		log "aot $n: up to date"
	else
		log "aot $n"
		codesign -d --entitlements - --xml "$src" > "$O/$n.ents" 2>/dev/null || true
		[ -s "$O/$n.ents" ] && E+=(--entitlements "$O/$n.ents")
		rm -rf "$O/$n.work"
		"$AOT" "$src" -o "$O/$n.x86.tmp" --work "$O/$n.work" --jobs "$JOBS" ${E[@]+"${E[@]}"} > "$O/$n.log" 2>&1 \
			|| { tail -20 "$O/$n.log"; die "m27aot failed for $n (log $O/$n.log)"; }
		mv -f "$O/$n.x86.tmp" "$O/$n.x86"
		rm -rf "$O/$n.work"
	fi
	lipo -archs "$O/$n.x86" | grep -qx x86_64 || die "$n.x86 is not thin x86_64"
	printf '%s\t%s\n' "$rel" "$n.x86" >> "$O/list.tsv.tmp"
done
mv "$O/list.tsv.tmp" "$O/list.tsv"
python3 "$M27T/importcheck.py" aot "$O" > "$O/importcheck.log" 2> "$O/importcheck.err" || { cat "$O/importcheck.err" >&2; die "importcheck failed"; }
cat "$O/importcheck.err" >&2
# MenuBarAgent.app resources (Info.plist, PkgInfo, Assets.car, loctables, version.plist): from this Mac, as is
rm -rf "$O/MenuBarAgent.app"; mkdir -p "$O/MenuBarAgent.app"
( cd "/$CS/MenuBarAgent.app" && find . -type f ! -path ./Contents/MacOS/MenuBarAgent ! -path './Contents/_CodeSignature/*' -print0 \
	| xargs -0 tar -cf - ) | tar -xf - -C "$O/MenuBarAgent.app"
log "aot: $(wc -l < "$O/list.tsv") binaries in $O"
