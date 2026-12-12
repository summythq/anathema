#!/bin/bash
# Step 00: check the host and the inputs before anything long runs.
set -euo pipefail
. "$(dirname "$0")/config.sh"
if [ "$(uname -s)" = Linux ]; then
	# Linux host (no Mac, no toolbox VM): FROM=<step> (set by run.sh) skips the checks of steps that are already done
	FROM=${FROM:-00}; [ "$(uname -m)" = x86_64 ] || die "the Linux path needs an x86_64 host (KVM runs the 27.3 guest)"
	for t in python3 cargo qemu-img mkfs.vfat mmd mcopy mdir md5sum truncate dd; do command -v $t >/dev/null || die "missing tool: $t"; done
	[ -f "$AOT_DIR/Cargo.toml" ] || die "m27aot not found at AOT_DIR=$AOT_DIR"
	AM=$(media_bin) && log "anathema-media: $AM"
	[ "$FROM" -gt 50 ] || for t in clang zstd make git; do command -v $t >/dev/null || die "missing tool: $t"; done
	[ "$FROM" -gt 05 ] || [ -f "${SRC_ROOT:-$WORK/root27}/.done" ] || [ -n "${M27_DMG:-}" ] || die "set M27_DMG (26C5056a SharedSupport.dmg, or apple) or SRC_ROOT"
	[ "$FROM" -gt 10 ] || [ -n "$TAHOE" ] || [ -f "$WORK/tahoe/.done" ] || die "set TAHOE (25G342 installer, or apple)"
	for k in k_26C5056a k_25G342; do [ -d "$KDK_DIR/$k/kdk_files/System/Library/Extensions" ] || die "missing KDK $KDK_DIR/$k (anathema-media kdk fetch/extract, see docs/m27-linux.md)"; done
	command -v qemu-system-x86_64 >/dev/null && command -v socat >/dev/null || die "missing qemu-system-x86_64 or socat (boot test, step 90)"
	command -v pnmtopng >/dev/null || command -v magick >/dev/null || command -v convert >/dev/null || die "missing pnmtopng (netpbm) or ImageMagick for the boot screenshots"
	[ -r /dev/kvm ] && [ -w /dev/kvm ] || die "no access to /dev/kvm (step 90)"
	[ -f "${OVMF_CODE:-/usr/share/OVMF/OVMF_CODE_4M.fd}" ] || [ -f /usr/share/edk2/x64/OVMF_CODE.4m.fd ] || die "no OVMF (set OVMF_CODE and OVMF_VARS)"
	if [ "$INSTALL" = guest ]; then
		for f in ws_inst.img stick_inst.img; do [ -f "$DEBM27/$f" ] || die "INSTALL=guest needs the install helper image $DEBM27/$f"; done
	fi
	# peak free space: from 05 with downloads ~150 GB, from 30 ~100 GB, from the install on ~30 GB (btrfs/zstd or TREE=/dev/shm/... less)
	need=30; [ "$FROM" -gt 50 ] || need=100; [ "$FROM" -gt 05 ] || need=150; need=${MIN_FREE_GB:-$need}
	avail=$(df -k "$WORK" | awk 'NR==2{print int($4/1048576)}')
	[ "$avail" -ge "$need" ] || die "only $avail GB free under $WORK (needs ~$need from step $FROM, INSTALL=$INSTALL; MIN_FREE_GB overrides)"
	log "preflight ok (Linux, INSTALL=$INSTALL, from $FROM): work $WORK ($avail GB free), QEMU local, images in $DEBDIR"
	exit 0
fi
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
