#!/bin/bash
# Step 40: recompile the 8 arm64e-only 27.3 binaries the desktop needs with m27aot (arm64e -> x86_64).
# Inputs: this Mac's own /System (27.3, the arm64e Mach-Os), the m27aot source tree ($AOT_DIR).
# Output: $WORK/aot/<Name>.x86 (signed ad hoc with the input's identifier and entitlements), $WORK/aot/list.tsv
# (target path <TAB> file), and the MenuBarAgent bundle resources (the x86 system has no MenuBarAgent.app at all).
set -euo pipefail
. "$(dirname "$0")/config.sh"
O=$WORK/aot; mkdir -p "$O"
log "building m27aot ($AOT_DIR)"
( cd "$AOT_DIR" && CARGO_TARGET_DIR=$WORK/aot-target cargo build --release -q )
AOT=$WORK/aot-target/release/m27aot
CS=System/Library/CoreServices
TARGETS=(
	"$CS/Dock.app/Contents/MacOS/Dock"
	"$CS/Finder.app/Contents/MacOS/Finder"
	"$CS/SystemUIServer.app/Contents/MacOS/SystemUIServer"
	"$CS/WallpaperAgent.app/Contents/MacOS/WallpaperAgent"
	"$CS/WallpaperAgent.app/Contents/PlugIns/WallpaperControlsExtension.appex/Contents/MacOS/WallpaperControlsExtension"
	"$CS/WallpaperAgent.app/Contents/PlugIns/WallpaperIntents.appex/Contents/MacOS/WallpaperIntents"
	"$CS/WindowManager.app/Contents/MacOS/WindowManager"
	"$CS/MenuBarAgent.app/Contents/MacOS/MenuBarAgent"
)
: > "$O/list.tsv.tmp"
for rel in "${TARGETS[@]}"; do
	n=$(basename "$rel"); src=/$rel
	[ -f "$src" ] || die "missing on this Mac: $src"
	if [ -f "$O/$n.x86" ] && [ "$O/$n.x86" -nt "$AOT" ] && [ "$O/$n.x86" -nt "$src" ]; then
		log "aot $n: up to date"
	else
		log "aot $n"
		codesign -d --entitlements - --xml "$src" > "$O/$n.ents" 2>/dev/null || true
		E=(); [ -s "$O/$n.ents" ] && E=(--entitlements "$O/$n.ents")
		rm -rf "$O/$n.work"
		"$AOT" "$src" -o "$O/$n.x86.tmp" --work "$O/$n.work" --jobs "$JOBS" "${E[@]}" > "$O/$n.log" 2>&1 \
			|| { tail -20 "$O/$n.log"; die "m27aot failed for $n (log $O/$n.log)"; }
		mv -f "$O/$n.x86.tmp" "$O/$n.x86"
		rm -rf "$O/$n.work"
	fi
	lipo -archs "$O/$n.x86" | grep -qx x86_64 || die "$n.x86 is not thin x86_64"
	printf '%s\t%s\n' "$rel" "$n.x86" >> "$O/list.tsv.tmp"
done
mv "$O/list.tsv.tmp" "$O/list.tsv"
# MenuBarAgent.app resources (Info.plist, PkgInfo, Assets.car, loctables, version.plist): from this Mac, as is
rm -rf "$O/MenuBarAgent.app"; mkdir -p "$O/MenuBarAgent.app"
( cd "/$CS/MenuBarAgent.app" && find . -type f ! -path ./Contents/MacOS/MenuBarAgent ! -path './Contents/_CodeSignature/*' -print0 \
	| xargs -0 tar -cf - ) | tar -xf - -C "$O/MenuBarAgent.app"
log "aot: $(wc -l < "$O/list.tsv") binaries in $O"
