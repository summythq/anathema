#!/bin/bash
# Step 30: the 27.3 x86_64 root, streamed straight to the QEMU host (28 GB raw; nothing big lands on this Mac).
#   main.tar     build_root.py: this Mac's data template + system + Rosetta cryptex, every Mach-O thinned to
#                x86_64, arm-only ones replaced by their Tahoe stand-in (tahoe_x86) or dropped; dylibs and imports
#                the shipped x86 dyld cache lacks are made weak (importcheck.py, cache: $M27_CACHE, the payload's,
#                $CACHE_SRC or the host's Rosetta cryptex, in that order)
#   overlay.tar  build_overlay.py: the second stand-in batch (tahoe_x86b), no diag daemon (M27_NODIAG)
#   signed.tar   build_signed.py: stand-ins that had to change (weakened imports, DSMOS-decrypted), re-signed ad hoc
# Output on $DEB: $DEBDIR/$NAME.inst.img with main.tar at MiB 1, and $DEBDIR/$NAME.{overlay,signed}.tar.
set -euo pipefail
. "$(dirname "$0")/config.sh"
[ -s "$WORK/exports_all.txt" ] || die "run 20-exports.sh first"
export M27_DATA=$WORK M27_NODIAG=1
if [ ! -x "$WORK/dsmos" ]; then   # Blowfish from OpenSSL (Homebrew openssl@3), linked statically
	OSSL=${OPENSSL_PREFIX:-$(brew --prefix openssl@3 2>/dev/null || true)}
	[ -s "$OSSL/lib/libcrypto.a" ] || die "dsmos needs OpenSSL's libcrypto.a (brew install openssl@3, or set OPENSSL_PREFIX)"
	clang -O2 -Wno-deprecated-declarations -I"$OSSL/include" -o "$WORK/dsmos" "$M27T/dsmos.c" "$OSSL/lib/libcrypto.a"
fi
cd "$M27T"
ship() { # name python-script dest-file [seek]
	log "root: $1 -> $DEB:$DEBDIR/$3"
	python3 "$2" | tee >(shasum -a 256 | cut -c1-64 > "$WORK/$1.sha") | zstd -1 -T0 -q | \
		ssh "$DEB" "cd $DEBDIR && zstd -dq | tee >(sha256sum | cut -c1-64 > $1.sha) | dd of=$3 bs=1M ${4:+seek=$4} iflag=fullblock status=none"
	sleep 2
	[ "$(cat "$WORK/$1.sha")" = "$(ssh "$DEB" "cat $DEBDIR/$1.sha")" ] || die "$1: sha256 differs after the transfer"
	log "root: $1 sha256 ok"
}
ssh "$DEB" "mkdir -p $DEBDIR && rm -f $DEBDIR/$NAME.inst.img $DEBDIR/$NAME.main.mb"
ship main build_root.py "$NAME.inst.img" 1
cp "$WORK/build.log" "$WORK/build_root.log"
tail -1 "$WORK/build_root.log" >&2
ship overlay build_overlay.py "$NAME.overlay.tar"
ship signed build_signed.py "$NAME.signed.tar"
