#!/bin/bash
# Step 00: check the host and the inputs before anything long runs.
set -euo pipefail
. "$(dirname "$0")/config.sh"
[ "$(uname -m)" = arm64 ] || die "needs an Apple Silicon Mac"
B=$(sw_vers -buildVersion)
[ "$B" = 26C5056a ] || die "this Mac runs $B; the cache patch sites, the stand-in manifests and the m27aot inputs are for macOS 27.3 (26C5056a)"
[ -d /System/Volumes/Preboot/Cryptexes/Rosetta/System/Library/dyld ] || die "Rosetta isn't installed (softwareupdate --install-rosetta)"
for t in clang ld codesign lipo nm file python3 zstd cargo rustup aa hdiutil shasum rsync; do command -v $t >/dev/null || die "missing tool: $t"; done
O=${OPENSSL_PREFIX:-$(brew --prefix openssl@3 2>/dev/null || true)}; [ -s "$O/lib/libcrypto.a" ] || die "OpenSSL libcrypto.a not found (brew install openssl@3, or set OPENSSL_PREFIX)"
xcrun --show-sdk-path >/dev/null 2>&1 || die "no macOS SDK (install Xcode or the command line tools)"
[ -f "$AOT_DIR/Cargo.toml" ] || die "m27aot not found at AOT_DIR=$AOT_DIR"
[ -n "$TAHOE" ] || [ -f "$WORK/tahoe/.done" ] || die "set TAHOE to the Tahoe 26.7.3 (25G342) installer"
for k in k_26C5056a k_25G342; do [ -d "$KDK_DIR/$k/kdk_files/System/Library/Extensions" ] || die "missing KDK $KDK_DIR/$k"; done
avail=$(df -k "$WORK" | awk 'NR==2{print int($4/1048576)}')
[ "$avail" -ge 30 ] || die "only $avail GB free under $WORK (needs ~30, or ~50 when TAHOE is a .pkg or URL)"
ssh -o BatchMode=yes "$DEB" "command -v qemu-system-x86_64 socat pnmtopng zstd >/dev/null && test -f /usr/share/OVMF/OVMF_CODE_4M.fd && mkdir -p $DEBDIR && test -f $DEBM27/ws_inst.img && test -f $DEBM27/stick_inst.img && df -BG --output=avail $DEBDIR | tail -1" \
	|| die "QEMU host $DEB isn't ready (qemu, socat, pnmtopng, zstd, OVMF, the install helper images in $DEBM27)"
log "preflight ok: $B, work $WORK ($avail GB free), QEMU host $DEB:$DEBDIR"
