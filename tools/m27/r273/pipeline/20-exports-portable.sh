#!/bin/bash
# Step 20 without Apple tools: the same export list as 20-exports.sh, read with exports_portable.py (Python stdlib)
# from the 27.3 tree of 05-src-portable.sh instead of dsc_extractor.bundle, nm, file and dyld_info on a Mac:
# the Rosetta x86_64 cache, the on-disk x86_64 files (same roots and prunes as on the Mac), the arm64e cache's
# exports and the Tahoe stand-ins. The result differs from the Mac's by ~0.01% (README.md, "Off-Mac pieces").
# Output: $WORK/exports_all.txt
set -euo pipefail
. "$(dirname "$0")/config.sh"
. "$P/portable/env.sh"
O=$WORK/exports_all.txt; T=$WORK/exports.tmp; mkdir -p "$T"
TD=$WORK/tahoe/.done-portable; [ -f "$TD" ] || TD=$WORK/tahoe/.done
if [ -s "$O" ] && [ -f "$TD" ] && [ "$O" -nt "$TD" ] && [ "$O" -nt "$SRC_ROOT/.done" ]; then log "exports: up to date"; exit 0; fi
EXP=(python3 "$P/exports_portable.py" -j "$JOBS")
part() { # name command...: run once, keep the output only if it has symbols
	[ -s "$T/$1.txt" ] && return
	"${@:2}" > "$T/$1.txt.tmp"
	[ -s "$T/$1.txt.tmp" ] || die "exports: $1 gave no symbols"
	mv "$T/$1.txt.tmp" "$T/$1.txt"
}
log "exports: Rosetta x86_64 cache"
part cache "${EXP[@]}" cache "$SRC_ROOT/System/Volumes/Preboot/Cryptexes/Rosetta/System/Library/dyld/dyld_shared_cache_x86_64"
log "exports: x86_64 files in $SRC_ROOT"
scan_disk() { "${EXP[@]}" scan | "${EXP[@]}" macho; }
part disk scan_disk
log "exports: arm64e cache"
part arm64e "${EXP[@]}" cache "$SRC_ROOT/System/Volumes/Preboot/Cryptexes/OS/System/Library/dyld/dyld_shared_cache_arm64e"
[ "${EXPORTS_HOST_ONLY:-}" = 1 ] && exit 0
[ -f "$TD" ] || die "run 10-tahoe-portable.sh first"
rm -f "$T/tahoe.txt"
tahoe() { find "$WORK/tahoe_x86" "$WORK/tahoe_x86b" -type f -print0 | "${EXP[@]}" macho; }
# (TAHOE=none: no stand-ins, so none of their exports)
if [ -n "$(find "$WORK/tahoe_x86" "$WORK/tahoe_x86b" -type f -print -quit)" ]; then part tahoe tahoe; else : > "$T/tahoe.txt"; fi
wc -l "$T"/*.txt >&2
cat "$T"/cache.txt "$T"/disk.txt "$T"/arm64e.txt "$T"/tahoe.txt | LC_ALL=C sort -u > "$O.tmp" && mv "$O.tmp" "$O"
log "exports: $(wc -l < "$O") symbols"
