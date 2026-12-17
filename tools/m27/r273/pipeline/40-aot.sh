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
AOT=$(m27aot_build)
aot_backend_check "$AOT"
# Cranelift merges, links and signs by itself (portable mode, no Apple tools): it takes the runtime as prebuilt
# objects, built here once with the real SDK. (Not run on a Mac yet: no Mac in the Linux-only test setup.)
B=(--backend "$AOT_BACKEND")
if [ "$AOT_BACKEND" = cranelift ]; then
	# our own copy ($WORK/prebuilt/rt) is rebuilt whenever it is not from this m27aot's rt sources (an older one lacks
	# the helpers Cranelift's code calls); objects named with AOT_RT_OBJS are the caller's: refused, never replaced
	if [ -z "${AOT_RT_OBJS:-}" ]; then
		AOT_RT_OBJS=$WORK/prebuilt/rt
		if ! aot_rt_check "$AOT" "$AOT_RT_OBJS" > /dev/null; then
			log "building the runtime objects ($AOT_RT_OBJS)"
			rm -rf "$AOT_RT_OBJS"
			"$AOT" --build-rt "$AOT_RT_OBJS" > "$O/build-rt.log" 2>&1 || { tail -20 "$O/build-rt.log"; die "m27aot --build-rt failed"; }
		fi
	fi
	why=$(aot_rt_check "$AOT" "$AOT_RT_OBJS") || die "the runtime objects in $AOT_RT_OBJS are not from this m27aot's sources ($why): rebuild them with $AOT --build-rt $AOT_RT_OBJS"
	B+=(--rt-objs "$AOT_RT_OBJS")
fi
if [ "$(cat "$O/.backend" 2>/dev/null)" != "$AOT_BACKEND $AOT_GLUE" ]; then
	rm -f "$O"/*.x86
	echo "$AOT_BACKEND $AOT_GLUE" > "$O/.backend"
fi
CS=System/Library/CoreServices
# the targets: aot_targets.txt (shared with build_root.py, which puts no Tahoe stand-in at these paths)
TARGETS=(); while IFS= read -r l; do case $l in ''|'#'*) ;; *) TARGETS+=("$l");; esac; done < "$P/aot_targets.txt"
bootlog_targets /
: > "$O/list.tsv.tmp"
for rel in "${TARGETS[@]}"; do
	n=$(printf %s "$rel" | tr -c 'A-Za-z0-9._-' _); src=/$rel
	[ -f "$src" ] || die "missing on this Mac: $src"
	if [ -f "$O/$n.x86" ] && [ "$O/$n.x86" -nt "$AOT" ] && [ "$O/$n.x86" -nt "$src" ]; then
		log "aot $n: up to date"
	else
		log "aot $n"
		codesign -d --entitlements - --xml "$src" > "$O/$n.ents" 2>/dev/null || true
		E=(); [ -s "$O/$n.ents" ] && E=(--entitlements "$O/$n.ents")
		rm -rf "$O/$n.work"
		"$AOT" "$src" -o "$O/$n.x86.tmp" --work "$O/$n.work" --jobs "$JOBS" "${B[@]}" ${E[@]+"${E[@]}"} > "$O/$n.log" 2>&1 \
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
