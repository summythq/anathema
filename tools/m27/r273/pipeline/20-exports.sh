#!/bin/bash
# Step 20: the export list (every symbol any x86_64 image on the target exports). build_root/build_overlay/
# build_signed mark a stand-in's import weak when nothing on the target exports it (Tahoe binaries reference
# symbols 27 removed). Sources: the Rosetta x86 cache (extracted with /usr/lib/dsc_extractor.bundle), every
# on-disk x86_64 Mach-O of this Mac's system and Rosetta cryptex, and the Tahoe stand-ins (step 10).
# Output: $WORK/exports_all.txt (the recipe the 27.3 root was first built with).
set -euo pipefail
. "$(dirname "$0")/config.sh"
O=$WORK/exports_all.txt; T=$WORK/exports.tmp; mkdir -p "$T"
if [ -s "$O" ] && [ -f "$WORK/tahoe/.done" ] && [ "$O" -nt "$WORK/tahoe/.done" ]; then log "exports: up to date"; exit 0; fi
# Each parallel worker writes its own file: one shared pipe lets 8 writers tear each other's lines (lost symbols).
pdump() {   # pdump <batch> <command...>: NUL list on stdin -> lines on stdout
	local n=$1; shift; local d; d=$(mktemp -d "$T/part.XXXXXX")
	xargs -0 -n "$n" -P 8 sh -c 'o=$(mktemp "$0/p.XXXXXX"); "$@" > "$o" 2>/dev/null; exit 0' "$d" "$@" || true
	cat "$d"/p.* 2>/dev/null; rm -rf "${d:?}"
}
dump() { pdump 100 nm -arch x86_64 -gUj | { grep -v -e ':$' -e '^$' || true; }; }
if [ ! -s "$T/cache.txt" ]; then
	clang -o "$T/dsce" "$M27T/dsce.c"
	rm -rf "${T:?}/dsc"; mkdir -p "$T/dsc"
	log "exports: extracting the Rosetta x86 cache (~6 GB, deleted after)"
	"$T/dsce" /System/Volumes/Preboot/Cryptexes/Rosetta/System/Library/dyld/dyld_shared_cache_x86_64 "$T/dsc" 2>/dev/null
	find "$T/dsc" -type f -print0 | dump > "$T/cache.txt.tmp"; [ -s "$T/cache.txt.tmp" ] || die "cache extraction gave no symbols"; mv "$T/cache.txt.tmp" "$T/cache.txt"
	rm -rf "${T:?}/dsc"
fi
if [ ! -s "$T/disk.txt" ]; then
	log "exports: scanning this Mac's x86_64 files"
	{ find /System /usr /bin /sbin \( -path /System/Volumes -o -path /usr/local \) -prune -o -type f -size +4k -print0 || true
	  find /System/Volumes/Preboot/Cryptexes/Rosetta -type f -size +4k -print0 || true; } 2>/dev/null | \
	  { xargs -0 -n 500 -P 4 file --no-pad -F '|' 2>/dev/null || true; } | { grep 'x86_64' || true; } | cut -d'|' -f1 | tr '\n' '\0' | dump > "$T/disk.txt.tmp"
	[ -s "$T/disk.txt.tmp" ] || die "no x86_64 files found on this Mac (is Rosetta installed?)"
	mv "$T/disk.txt.tmp" "$T/disk.txt"
fi
# The working target's list also holds the exports of every image in the host's arm64e cache (dyld_info), so a
# stand-in import that only 27's arm cache exports stays strong. Kept as it is for a like-for-like target.
if [ ! -s "$T/arm64e.txt" ]; then
	log "exports: arm64e cache exports (dyld_info, a few minutes)"
	D=/System/Volumes/Preboot/Cryptexes/OS/System/Library/dyld
	grep '^/' "$D/dyld_shared_cache_arm64e.map" | sort -u | tr '\n' '\0' | \
	  pdump 50 xcrun dyld_info -exports | awk '$1 ~ /^0x/ {print $2}' > "$T/arm64e.txt.tmp"
	[ -s "$T/arm64e.txt.tmp" ] || die "dyld_info gave no arm64e exports"
	mv "$T/arm64e.txt.tmp" "$T/arm64e.txt"
fi
[ "${EXPORTS_HOST_ONLY:-}" = 1 ] && exit 0   # (lets the host part run while step 10 is still busy)
[ -f "$WORK/tahoe/.done" ] || die "run 10-tahoe.sh first"
find "$WORK/tahoe_x86" "$WORK/tahoe_x86b" -type f -print0 | dump > "$T/tahoe.txt"
wc -l "$T"/*.txt >&2
cat "$T"/cache.txt "$T"/disk.txt "$T"/arm64e.txt "$T"/tahoe.txt | LC_ALL=C sort -u > "$O.tmp" && mv "$O.tmp" "$O"
log "exports: $(wc -l < "$O") symbols"
