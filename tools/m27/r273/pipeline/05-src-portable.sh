#!/bin/bash
# Step 05 (portable, no Mac): the macOS 27.3 system (M27_BUILD, builds.conf), laid out like / on a Mac, extracted from Apple's own
# installer media instead of read from a Mac running 27.3. Steps 20-50 (-portable) and 40-aot-portable.sh read it.
#   $SRC_ROOT                 (default $WORK/root27, ~39 GiB) system volume + data template + the Rosetta (x86_64) and
#                             OS (arm64e) cryptexes under System/Volumes/Preboot/Cryptexes/{Rosetta,OS}, and the App
#                             cryptex (Safari) there too, with System/Cryptexes/App a link to it as on a Mac
#   $SRC_ROOT/.m27_meta.tsv   the real mode, owner and mtime of every entry: on disk the files belong to the user who
#                             extracted them and stay readable (tools/m27/srcroot.py puts the real ones in the tars)
# 27's update payload is pbzm (LZRAVEN chunks) instead of pbzx, and the cryptexes are RIDIFF10 images; portable/m27src
# reads both. LZRAVEN comes from liblzraven, a clean-room C decoder (0BSD), cloned at a pinned commit and built here.
# Nothing is decrypted: none of the files used here are encrypted in the installer.
# Input: M27_DMG = the M27_BUILD SharedSupport.dmg, or "apple" (fetch_apple.py M27_BUILD from Apple's public
#        catalog: it shows Apple's software license agreement and stops unless you accept it).
# Needs: cargo, make, git, clang (CC= another C11 compiler), ~45 GB free; ~3 min on an NVMe disk.
set -euo pipefail
. "$(dirname "$0")/config.sh"
: "${SRC_ROOT:=$WORK/root27}"
: "${M27_DMG:=}"
: "${MIN_FREE_GB:=45}"
LZ_URL=https://github.com/anat0m1a/liblzraven
LZ_REV=700b88c4b2e1b1d96e499d172dfa0b8e5d9134ab
IMG=AssetData/payloadv2/image_patches
ROS=System/Volumes/Preboot/Cryptexes/Rosetta
OSC=System/Volumes/Preboot/Cryptexes/OS
APP=System/Volumes/Preboot/Cryptexes/App
META=$SRC_ROOT/.m27_meta.tsv
if [ -f "$SRC_ROOT/.done" ] && [ -f "$SRC_ROOT/.stage_app" ]; then log "src: up to date ($SRC_ROOT)"; exit 0; fi

case "$M27_DMG" in
	apple) DMG=$WORK/dl27/SharedSupport.dmg
		[ -f "$DMG.ok" ] || { python3 -I "$P/fetch_apple.py" "$M27_BUILD" --dest "$WORK/dl27" ${ACCEPT_APPLE_LICENSE:+--accept-license} && : > "$DMG.ok"; } ;;
	'') die "set M27_DMG to the macOS 27.3 ($M27_BUILD) SharedSupport.dmg, or M27_DMG=apple to fetch it from Apple" ;;
	*) DMG=$M27_DMG ;;
esac
[ -f "$DMG" ] || die "no SharedSupport.dmg at $DMG"
mkdir -p "$SRC_ROOT"
if [ ! -f "$SRC_ROOT/.stage_payload" ]; then
	free=$(df -Pk "$SRC_ROOT" | awk 'NR==2{print int($4/1048576)}')
	[ "$free" -ge "$MIN_FREE_GB" ] || die "only $free GB free under $SRC_ROOT (needs ~$MIN_FREE_GB)"
fi

if [ -z "${LZRAVEN_LIB_DIR:-}" ]; then
	LZ=$WORK/src/liblzraven
	if [ ! -f "$LZ/build/liblzraven.a" ]; then
		[ -d "$LZ/.git" ] || git clone -q "$LZ_URL" "$LZ"
		git -C "$LZ" -c advice.detachedHead=false checkout -q "$LZ_REV" || die "liblzraven $LZ_REV not found (set LZRAVEN_LIB_DIR to a built one)"
		make -C "$LZ" CC="${CC:-clang}" lib >&2
	fi
	LZRAVEN_LIB_DIR=$LZ/build
fi
log "src: building m27src"
( cd "$P/portable/m27src" && LZRAVEN_LIB_DIR=$LZRAVEN_LIB_DIR CARGO_TARGET_DIR=$WORK/m27src-target cargo build --release --locked -q )
X=$WORK/m27src-target/release/m27src

if [ ! -f "$SRC_ROOT/.stage_payload" ]; then
	log "src: system payload, links.txt, fixup.manifest -> $SRC_ROOT"
	"$X" extract-payload "$DMG" "$SRC_ROOT" "$META"
	for l in etc:private/etc tmp:private/tmp var:private/var; do   # root symlinks build_root.py takes
		[ -L "$SRC_ROOT/${l%%:*}" ] || { ln -sfn "${l#*:}" "$SRC_ROOT/${l%%:*}"; printf '%s\tl\t755\t0\t0\t0\t0\t%s\n' "${l%%:*}" "${l#*:}" >> "$META"; }
	done
	: > "$SRC_ROOT/.stage_payload"
fi
if [ ! -f "$SRC_ROOT/.stage_rosetta" ]; then
	log "src: Rosetta cryptex -> $ROS (without the aot_shared_cache files build_root.py skips)"
	rm -rf "${SRC_ROOT:?}/$ROS"
	"$X" extract-ridiff "$DMG" "$IMG/cryptex-system-rosetta" "$SRC_ROOT/$ROS" --skip System/Library/dyld/aot_shared_cache \
		--meta-prefix "$ROS" --meta-out "$META"
	: > "$SRC_ROOT/.stage_rosetta"
fi
if [ ! -f "$SRC_ROOT/.stage_os" ]; then
	log "src: OS cryptex (arm64e) -> $OSC"
	rm -rf "${SRC_ROOT:?}/$OSC"
	"$X" extract-ridiff "$DMG" "$IMG/cryptex-system-arm64e" "$SRC_ROOT/$OSC" --meta-prefix "$OSC" --meta-out "$META"
	: > "$SRC_ROOT/.stage_os"
fi
if [ ! -f "$SRC_ROOT/.stage_app" ]; then
	log "src: App cryptex (Safari) -> $APP"
	rm -rf "${SRC_ROOT:?}/$APP"
	"$X" extract-ridiff "$DMG" "$IMG/cryptex-app" "$SRC_ROOT/$APP" --meta-prefix "$APP" --meta-out "$META"
	mkdir -p "$SRC_ROOT/System/Cryptexes"
	[ ! -d "$SRC_ROOT/System/Cryptexes/App" ] || [ -L "$SRC_ROOT/System/Cryptexes/App" ] || rmdir "$SRC_ROOT/System/Cryptexes/App"
	ln -sfn ../Volumes/Preboot/Cryptexes/App "$SRC_ROOT/System/Cryptexes/App"
	: > "$SRC_ROOT/.stage_app"
fi

for p in System/Library/CoreServices/SystemVersion.plist System/Library/Templates/Data/private/var/db/dslocal \
	System/Library/PrivateFrameworks/SkyLight.framework/Versions/A/Resources/WindowServer \
	"$ROS/System/Library/dyld/dyld_shared_cache_x86_64" "$OSC/System/Library/dyld/dyld_shared_cache_arm64e" \
	System/Cryptexes/App/System/Applications/Safari.app/Contents/MacOS/Safari etc tmp var .file; do
	[ -e "$SRC_ROOT/$p" ] || [ -L "$SRC_ROOT/$p" ] || die "missing after extraction: $SRC_ROOT/$p"
done
grep -q "<string>$M27_BUILD</string>" "$SRC_ROOT/System/Library/CoreServices/SystemVersion.plist" || die "$DMG is not macOS 27.3 ($M27_BUILD)"
: > "$SRC_ROOT/.done"
log "src: $(du -sh "$SRC_ROOT" | cut -f1) in $SRC_ROOT, $(wc -l < "$META") metadata entries"
