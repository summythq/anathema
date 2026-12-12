#!/bin/bash
# Step 30 without Apple tools: the same three tars as 30-root.sh (build_root.py, build_overlay.py, build_signed.py),
# read from the 27.3 tree of 05-src-portable.sh (SRC_ROOT; modes and owners from its .m27_meta.tsv, see
# tools/m27/srcroot.py), signed by portable/bin/codesign (m27aot), dsmos built against the system's OpenSSL.
# DEB=local writes them on this machine; otherwise they are streamed to $DEB as in 30-root.sh.
# Output: $DEBDIR/$NAME.inst.img with main.tar at MiB 1, and $DEBDIR/$NAME.{overlay,signed}.tar.
# Needs: python3, clang (or CC), OpenSSL headers and libcrypto (libssl-dev / openssl), zstd and ssh unless DEB=local.
set -euo pipefail
. "$(dirname "$0")/config.sh"
. "$P/portable/env.sh"
need_sign
[ -s "$WORK/exports_all.txt" ] || die "run 20-exports-portable.sh first"
export M27_DATA=$WORK M27_NODIAG=1
if [ ! -x "$WORK/dsmos" ]; then   # Blowfish from OpenSSL; portable/include has the few Mach-O definitions it needs
	"${CC:-clang}" -O2 -Wno-deprecated-declarations -I"$P/portable/include" -o "$WORK/dsmos" "$M27T/dsmos.c" -lcrypto \
		|| die "dsmos did not build (needs OpenSSL's headers and libcrypto)"
fi
cd "$M27T"
ship() { # name python-script dest-file [seek]
	log "root: $1 -> $DEB:$DEBDIR/$3"
	if [ "$DEB" = local ]; then
		python3 "$2" | dd of="$DEBDIR/$3" bs=1M ${4:+seek=$4} iflag=fullblock status=none
		return
	fi
	python3 "$2" | tee >(sha256sum | cut -c1-64 > "$WORK/$1.sha") | zstd -1 -T0 -q | \
		ssh "$DEB" "cd $DEBDIR && zstd -dq | tee >(sha256sum | cut -c1-64 > $1.sha) | dd of=$3 bs=1M ${4:+seek=$4} iflag=fullblock status=none"
	sleep 2
	[ "$(cat "$WORK/$1.sha")" = "$(ssh "$DEB" "cat $DEBDIR/$1.sha")" ] || die "$1: sha256 differs after the transfer"
	log "root: $1 sha256 ok"
}
if [ "$DEB" = local ]; then
	mkdir -p "$DEBDIR" && rm -f "$DEBDIR/$NAME.inst.img" "$DEBDIR/$NAME.main.mb"
else
	ssh "$DEB" "mkdir -p $DEBDIR && rm -f $DEBDIR/$NAME.inst.img $DEBDIR/$NAME.main.mb"
fi
ship main build_root.py "$NAME.inst.img" 1
cp "$WORK/build.log" "$WORK/build_root.log"
tail -1 "$WORK/build_root.log" >&2
ship overlay build_overlay.py "$NAME.overlay.tar"
ship signed build_signed.py "$NAME.signed.tar"
