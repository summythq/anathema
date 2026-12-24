#!/bin/bash
# Packs the installer image for a release whose engine is a finished core bundle: the same engine files, byte for
# byte, that the text installer of that release carries.
#
#   pack-from-bundle.sh WORK --bundle BUNDLE.tar.gz --br-out DIR [--src REPO] [--stick-licenses DIR] [--jobs N]
#
# WORK      a folder that does not exist yet; everything is written there (WORK/dist holds the results)
# --bundle  the Linux core bundle (anathema-core, assets/, LICENSES/, BUILD-INFO.txt with a sha256 per file)
# --br-out  Buildroot's output folder, built with REPO/tools/m27/gui/image as BR2_EXTERNAL (see build.sh for how)
# --src     the checkout to build the installer and the EFI stub from (default: the one this script is in). It
#           must be clean, and at the commit the bundle says it was cut from or ahead of it only in what the
#           engine is not built from (tools/m27/gui, tools/release, docs, the flasher and the installers' apps).
#           The image's version line names the bundle's commit for the engine and the checkout's for the installer.
# --stick-licenses  a folder of licence texts (plain files: the GPL and LGPL texts of the base system, our
#           notices) to put on the stick under LICENSES beside the firmware licences. The initramfs, and with it
#           the image id, is the same with or without them.
# ANATHEMA_FWEXTRA  a folder that already has the files of board/firmware-extra.txt, instead of downloading them
#
# The release files and the licence archive of the finished image are made by licence-archive.py, beside this script.
#
# The difference from build.sh: build.sh builds anathema-core, m27aot and the runtime objects from the checkout
# and takes only the loader, the kexts and the companion app from a bundle. This script takes the whole engine
# from the bundle and builds only what a bundle does not have: the installer, the fake core its simulator uses
# (as build.sh ships it), the EFI stub, the start menu; kernel, base system and firmware come from Buildroot as in build.sh.
#
# What it checks before it ends, and fails on:
#   - every file of the bundle against BUILD-INFO.txt, before use and again inside the finished initramfs
#   - the companion app in the bundle has the version of the system this release installs
#   - no test-runtime marker (the bundle's runtime must have its manifest)
#   - the debug port: its code is in the installer and stays closed unless a boot parameter (anathema.debug)
#     opens it; no command line made here has that parameter, the stick's cmdline.txt has only comment lines,
#     and no token is made
#   - no path of the build host in what was built here (the Rust builds run with --remap-path-prefix; one
#     toolchain file that records the Buildroot folder, libstdc++'s gdb helper, is left out of the image)
#   - five firmware files that linux-firmware's WHENCE puts under the GPL "but no source visible" (NO_SOURCE
#     below): a published image must come with their source, and there is none. They are taken out after
#     board/firmware.py chose them, and the script fails if one is anywhere in the image, the firmware pack or
#     on the stick. Without them two old wired adapters have no firmware: Adaptec Starfire (starfire) and
#     Chelsio T3 (cxgb3).
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
work=${1:?usage: pack-from-bundle.sh WORK --bundle BUNDLE.tar.gz --br-out DIR [--src REPO] [--stick-licenses DIR] [--jobs N]}
shift
bundle= out= extra= src=$(cd "$here/../../../.." && pwd) jobs=8
while [ $# -gt 0 ]; do
	case $1 in
	--bundle) bundle=$(realpath "$2"); shift 2 ;;
	--br-out) out=$(realpath "$2"); shift 2 ;;
	--src) src=$(realpath "$2"); shift 2 ;;
	--stick-licenses) extra=$(realpath "$2"); shift 2 ;;
	--jobs) jobs=$2; shift 2 ;;
	*) echo "pack-from-bundle.sh: unknown option $1" >&2; exit 2 ;;
	esac
done
[ -f "$bundle" ] || { echo "pack-from-bundle.sh: --bundle names the core bundle (a .tar.gz)" >&2; exit 2; }
[ -f "$out/images/rootfs.cpio" ] && [ -f "$out/images/bzImage" ] || { echo "pack-from-bundle.sh: --br-out has no images/rootfs.cpio and images/bzImage" >&2; exit 2; }
[ -z "$extra" ] || [ -d "$extra" ] || { echo "pack-from-bundle.sh: --stick-licenses names a folder" >&2; exit 2; }
[ ! -e "$work" ] || { echo "pack-from-bundle.sh: $work exists; give a folder that does not" >&2; exit 2; }
[ -z "$(git -C "$src" status --porcelain)" ] || { echo "pack-from-bundle.sh: $src has changes" >&2; exit 1; }
mkdir -p "$work"
work=$(realpath "$work")
stage=$work/stage dist=$work/dist img=$src/tools/m27/gui/image
t=x86_64-unknown-linux-musl
say() { printf '\n== %s\n' "$*"; }
NO_SOURCE="adaptec/starfire_rx.bin adaptec/starfire_tx.bin cxgb3/t3b_psram-1.1.0.bin cxgb3/t3c_psram-1.1.0.bin cxgb3/t3fw-7.12.0.bin"

say "the bundle"
mkdir -p "$work/bundle" "$dist"
tar -xzf "$bundle" -C "$work/bundle" --strip-components=1 --no-same-owner
b=$work/bundle
grep -E '^[0-9a-f]{64}  ' "$b/BUILD-INFO.txt" > "$work/build-info.sha256"
(cd "$b" && sha256sum -c --quiet "$work/build-info.sha256")
# a file the list does not name would go into the image unchecked
(cd "$b" && find anathema-core assets -type f | sort) > "$work/bundle-files.txt"
cut -c67- "$work/build-info.sha256" | sort | diff - "$work/bundle-files.txt" > /dev/null || { echo "pack-from-bundle.sh: BUILD-INFO.txt does not list exactly the bundle's engine files" >&2; exit 1; }
[ -z "$(find "$b" ! -type f ! -type d)" ] || { echo "pack-from-bundle.sh: the bundle holds links or special files" >&2; exit 1; }
info=$(head -1 "$b/BUILD-INFO.txt")
release=$(printf '%s' "$info" | sed -n 's/^Anathema \([^ ]*\) core bundle.*/\1/p')
bundlever=$(printf '%s' "$info" | sed -n 's/^Anathema [^ ]* core bundle, \([^, ]*\),.*/\1/p')
cut_branch=$(printf '%s' "$info" | sed -n 's/.*cut from \([^ ]*\) [0-9a-f]\{40\}.*/\1/p')
cut_from=$(printf '%s' "$info" | sed -n 's/.*cut from [^ ]* \([0-9a-f]\{40\}\).*/\1/p')
[ -n "$release" ] && [ -n "$bundlever" ] && [ -n "$cut_from" ] || { echo "pack-from-bundle.sh: BUILD-INFO.txt's first line does not name the release, the bundle and the commit" >&2; exit 1; }
head_commit=$(git -C "$src" rev-parse HEAD)
# The checkout is the bundle's commit, or ahead of it in the installer's own folder only: then the bundle's engine files
# still belong to this source, and the installer is the newer one (a fix to the installer after the bundle was cut).
git -C "$src" merge-base --is-ancestor "$cut_from" "$head_commit" || { echo "pack-from-bundle.sh: the bundle was cut from $cut_from, which the checkout ($head_commit) does not contain" >&2; exit 1; }
[ -z "$(git -C "$src" diff --name-only "$cut_from" "$head_commit" | grep -v -e '^tools/m27/gui/' -e '^tools/release/' -e '^docs/' -e '^.github/workflows/' -e '^crates/anathema-flash/' -e '^installers/')" ] || { echo "pack-from-bundle.sh: the checkout differs from the bundle's commit $cut_from in something the engine is built from" >&2; exit 1; }
[ -f "$b/assets/rt/rt.manifest" ] || { echo "pack-from-bundle.sh: the bundle's runtime has no manifest (a test runtime)" >&2; exit 1; }
# Releases reuse bundles, and the app in one is a built program: a new version number in the source does not reach it.
want=$(sed -n 's/^pub const SYSTEM_VERSION: &str = "\(.*\)";$/\1/p' "$src/crates/anathema-rootapply/src/lib.rs")
got=$(python3 -c 'import plistlib, sys; print(plistlib.load(open(sys.argv[1], "rb"))["CFBundleShortVersionString"])' "$b/assets/Anathema.app/Contents/Info.plist")
[ -n "$want" ] && [ "$got" = "$want" ] || { echo "pack-from-bundle.sh: the bundle's Anathema.app is version $got, this release is $want: build the app again (apps/companion/make-app.sh)" >&2; exit 1; }
[ "${release%%-*}" = "$want" ] || { echo "pack-from-bundle.sh: this is release $release, but an installation made with it would call itself $want (SYSTEM_VERSION in crates/anathema-rootapply)" >&2; exit 1; }
echo "Anathema $release, bundle $bundlever, cut from $cut_from: $(wc -l < "$work/build-info.sha256") files match"

say "our programs (static, musl) and the EFI stub, from $head_commit"
commit=$(git -C "$src" rev-parse --short=12 HEAD)
export ANATHEMA_INSTALLER_COMMIT=$commit ANATHEMA_BUILD_DATE=$(git -C "$src" log -1 --format=%cs)
export CC_x86_64_unknown_linux_musl=$out/host/bin/x86_64-linux-gcc AR_x86_64_unknown_linux_musl=$out/host/bin/x86_64-linux-ar
# no path of this host in the programs (panic messages name source files)
export RUSTFLAGS="--remap-path-prefix=$src=/anathema --remap-path-prefix=${CARGO_HOME:-$HOME/.cargo}=/cargo --remap-path-prefix=${RUSTUP_HOME:-$HOME/.rustup}=/rustup --remap-path-prefix=$work=/work"
(cd "$src/tools/m27/gui" && CARGO_TARGET_DIR=$work/target-gui nice -n 15 cargo build -j"$jobs" --release --locked --target $t)
(cd "$src/tools/m27/gui/stub" && CARGO_TARGET_DIR=$work/target-stub nice -n 15 cargo build -j"$jobs" --release --target x86_64-unknown-uefi)
# the start menu with the flags of chooser/README.md and build.sh, so that it is the very file that was tested
(cd "$src/tools/m27/gui/chooser" && RUSTFLAGS="-Clink-arg=/Brepro -Clink-arg=/DEBUG:NONE --remap-path-prefix=$src=/anathema --remap-path-prefix=${CARGO_HOME:-$HOME/.cargo}=/cargo --remap-path-prefix=${RUSTUP_HOME:-$HOME/.rustup}=/rustup" \
	CARGO_TARGET_DIR=$work/target-menu nice -n 15 cargo build -j"$jobs" --release --locked --target x86_64-unknown-uefi)

say "the engine: from the bundle, byte for byte"
mkdir -p "$stage/ours/opt/anathema" "$stage/ours/usr/bin" "$stage/ours/etc/anathema"
cp -a "$b/anathema-core" "$stage/ours/opt/anathema/anathema-core"
cp -a "$b/assets" "$stage/ours/opt/anathema/assets"
[ ! -d "$b/LICENSES" ] || cp -a "$b/LICENSES" "$stage/ours/opt/anathema/LICENSES"
chmod 755 "$stage/ours/opt/anathema/anathema-core" "$stage/ours/opt/anathema/assets/m27aot"
install -m 755 "$work/target-gui/$t/release/anathema-installer" "$stage/ours/usr/bin/anathema-installer"
install -m 755 "$work/target-gui/$t/release/anathema-fake-core" "$stage/ours/usr/bin/anathema-fake-core"
install -D -m 644 "$work/target-menu/x86_64-unknown-uefi/release/anathema-start-menu.efi" "$stage/ours/usr/share/anathema/start-menu.efi"
# the start-up scripts as this checkout has them: --br-out's base system may have been built from an older one
cp -a "$img/board/overlay/etc/anathema/." "$stage/ours/etc/anathema/"
printf '{"release": "%s", "bundle": "%s", "engine_commit": "%s", "engine_contains": "%s"}\n' "$release" "$bundlever" "$(printf '%s' "$cut_from" | cut -c1-12)" \
	"$cut_branch $(printf '%s' "$cut_from" | cut -c1-8), taken from bundle $bundlever as it is" > "$stage/ours/etc/anathema/versions.json"

say "firmware (as build.sh does it)"
kbuild=$(ls -d "$out"/build/linux-[0-9]*)
fwsrc=$(ls -d "$out"/build/linux-firmware-*)
mkdir -p "$work/fwextra"
grep -v '^#' "$img/board/firmware-extra.txt" | while read -r name fwcommit sha lic; do
	[ -n "$name" ] || continue
	f=$work/fwextra/$(basename "$name")
	if [ -n "${ANATHEMA_FWEXTRA-}" ]; then
		cp "$ANATHEMA_FWEXTRA/$(basename "$name")" "$f"
	else
		curl -sSL -A curl -o "$f" "https://git.kernel.org/pub/scm/linux/kernel/git/firmware/linux-firmware.git/plain/$name?id=$fwcommit"
	fi
	[ "$(sha256sum "$f" | cut -d' ' -f1)" = "$sha" ] || { echo "pack-from-bundle.sh: $name is not the pinned file" >&2; exit 1; }
done
python3 "$img/board/firmware.py" --modules "$out/target/lib/modules" --kernel-build "$kbuild" --linux-firmware "$fwsrc" \
	--ubuntu-list "$img/board/ubuntu/firmware-files.txt" --target "$out/target" \
	--base "$stage/ours" --wifi "$stage/pack" --extra "$work/fwextra" --report "$dist/firmware-report.json" --check
# GPL firmware nobody publishes the source of: not in a published image (see the head of this file)
: > "$dist/firmware-left-out.txt"
for f in $NO_SOURCE; do
	for root in "$stage/ours/lib/firmware" "$stage/pack/lib/firmware"; do
		for g in "$root/$f" "$root/$f.zst" "$root/$f.xz"; do
			[ ! -e "$g" ] || { rm -f "$g"; echo "${g#"$stage/"}" >> "$dist/firmware-left-out.txt"; }
		done
	done
done
echo "firmware left out (GPL, no source published): $(wc -l < "$dist/firmware-left-out.txt") files (dist/firmware-left-out.txt)"

say "the firmware pack"
SOURCE_DATE_EPOCH=0 nice -n 15 mksquashfs "$stage/pack" "$dist/wifi.sqfs" -noappend -no-progress -all-root -comp xz -b 1M -processors "$jobs" > /dev/null
# the start-up reads it off the stick and checks it (board/overlay/etc/anathema/rc)
sha256sum "$dist/wifi.sqfs" | cut -d' ' -f1 > "$stage/ours/etc/anathema/pack.sha256"

say "the initramfs"
# Buildroot's base system, without libstdc++'s gdb helper: that file records the folder Buildroot was built in
python3 - "$out/images/rootfs.cpio" "$work/rootfs.cpio" <<'PY'
import re, sys
b = open(sys.argv[1], "rb").read()
keep, o, dropped = [], 0, []
while o + 110 <= len(b) and b[o:o + 6] == b"070701":
    f = [int(b[o + 6 + 8 * i:o + 14 + 8 * i], 16) for i in range(13)]
    name = b[o + 110:o + 110 + f[11] - 1].decode()
    end = ((((o + 110 + f[11] + 3) & ~3) + f[6]) + 3) & ~3
    if re.search(r"(^|/)usr/lib/libstdc\+\+\.so[0-9.]*-gdb\.py$", name):
        dropped.append(name)
    else:
        keep.append(b[o:end])
    o = end
    if name == "TRAILER!!!":
        break
else:
    sys.exit("rootfs.cpio: not one newc archive")
open(sys.argv[2], "wb").write(b"".join(keep) + b[o:])
print("left out of the base system:", ", ".join(dropped) or "nothing")
PY
id=$( (cat "$work/rootfs.cpio"; find "$stage/ours" -type f | sort | xargs cat) | sha256sum | cut -c1-16)
echo "$id" > "$stage/ours/etc/anathema/image-id"
(cd "$stage/ours" && find . | sort | cpio -o -H newc -R 0:0 --quiet) > "$stage/ours.cpio"
cat "$work/rootfs.cpio" "$stage/ours.cpio" | nice -n 15 zstd -19 -T"$jobs" -q -f -o "$dist/initramfs.img"
cp "$out/images/bzImage" "$dist/vmlinuz"

say "the EFI programs, the USB stick image"
python3 "$img/mkefi.py" --stub "$work/target-stub/x86_64-unknown-uefi/release/anathema-stub.efi" --kernel "$dist/vmlinuz" \
	--initrd "$dist/initramfs.img" --cmdline "quiet loglevel=3 vt.global_cursor_default=0 console=tty0 " --out "$dist/anathema-installer.efi"
python3 "$img/mkefi.py" --in "$dist/anathema-installer.efi" --out "$dist/anathema-installer-safe.efi" \
	--add-cmdline "i8042.nopnp i8042.reset pcie_aspm=off nvme_core.default_ps_max_latency_us=0 anathema.safe"
mkdir "$work/stick-licenses"
cp "$stage/pack/lib/firmware/LICENSES"/* "$work/stick-licenses/"
if [ -n "$extra" ]; then
	for f in "$extra"/*; do
		[ -f "$f" ] || { echo "pack-from-bundle.sh: --stick-licenses: $(basename "$f") is not a plain file" >&2; exit 1; }
		[ ! -e "$work/stick-licenses/$(basename "$f")" ] || { echo "pack-from-bundle.sh: --stick-licenses: $(basename "$f") is also a firmware licence's name" >&2; exit 1; }
		cp "$f" "$work/stick-licenses/"
	done
fi
python3 "$img/mkimage.py" --efi "$dist/anathema-installer.efi" --pack "$dist/wifi.sqfs" --id "$id" \
	--licenses "$work/stick-licenses" --out "$dist/anathema-installer.img"

say "checks on the finished files"
# every archive of the initramfs, unpacked by a reader that needs no root (device nodes are skipped)
mkdir "$work/verify"
zstd -dc "$dist/initramfs.img" | python3 -c '
import os, sys
b = sys.stdin.buffer.read(); root = sys.argv[1]; o = 0
while True:
    o = b.find(b"070701", o)
    if o < 0 or o + 110 > len(b): break
    f = [int(b[o + 6 + 8 * i:o + 14 + 8 * i], 16) for i in range(13)]
    name = b[o + 110:o + 110 + f[11] - 1].decode(); d = (o + 110 + f[11] + 3) & ~3
    data = b[d:d + f[6]]; o = (d + f[6] + 3) & ~3
    name = name.lstrip("./")
    if name == "TRAILER!!!" or not name or ".." in name.split("/"): continue
    kind = f[1] & 0o170000; p = os.path.join(root, name)
    if kind == 0o040000: os.makedirs(p, exist_ok=True)
    elif kind == 0o100000:
        os.makedirs(os.path.dirname(p), exist_ok=True); open(p, "wb").write(data)
' "$work/verify"
(cd "$work/verify/opt/anathema" && sha256sum -c "$work/build-info.sha256") > "$dist/engine-check.txt"
[ "$(grep -vc ': OK$' "$dist/engine-check.txt")" = 0 ] || { echo "pack-from-bundle.sh: engine files in the image differ from the bundle" >&2; exit 1; }
(cd "$work/verify/opt/anathema" && find anathema-core assets -type f | sort) | diff - "$work/bundle-files.txt" > /dev/null || { echo "pack-from-bundle.sh: the image's engine folder does not hold exactly the bundle's files" >&2; exit 1; }
(cd "$work/verify/opt/anathema" && sha256sum $(cut -c67- "$work/build-info.sha256")) > "$dist/engine-sha256.txt"
echo "engine files identical to the bundle: $(grep -c ': OK$' "$dist/engine-check.txt") of $(wc -l < "$work/build-info.sha256") (dist/engine-sha256.txt)"
[ ! -e "$work/verify/etc/anathema/dev-rt" ] || { echo "pack-from-bundle.sh: a test-runtime marker is in the image" >&2; exit 1; }
for f in anathema-installer.efi anathema-installer-safe.efi; do
	python3 "$img/mkefi.py" --in "$dist/$f" --show > "$dist/$f.show.txt"
	! grep -q "anathema.debug" "$dist/$f.show.txt" || { echo "pack-from-bundle.sh: $f asks for the debug port" >&2; exit 1; }
done
MTOOLS_SKIP_CHECK=1 mdir -/ -b -i "$dist/anathema-installer.img@@1048576" :: > "$dist/stick-files.txt"
MTOOLS_SKIP_CHECK=1 mtype -i "$dist/anathema-installer.img@@1048576" ::anathema/cmdline.txt | tr -d '\r' > "$dist/stick-cmdline.txt"
! grep -v '^#' "$dist/stick-cmdline.txt" | grep -q '[^[:space:]]' || { echo "pack-from-bundle.sh: the stick's cmdline.txt has an active line" >&2; exit 1; }
! grep -qi "token" "$dist/stick-files.txt" || { echo "pack-from-bundle.sh: the stick carries a token file" >&2; exit 1; }
unsquashfs -l "$dist/wifi.sqfs" > "$dist/wifi-pack-files.txt"
(cd "$work/verify" && find . -type f) > "$work/image-files.txt"
for f in $NO_SOURCE; do
	b=$(basename "$f")
	! grep -qF "$b" "$work/image-files.txt" "$dist/wifi-pack-files.txt" "$dist/stick-files.txt" || { echo "pack-from-bundle.sh: $f (GPL, no source published) is in the image, the firmware pack or on the stick" >&2; exit 1; }
done
echo "none of the five firmware files without published source is in the image, the firmware pack or on the stick"
echo "debug port: closed (no anathema.debug on a command line, the stick's cmdline.txt has only its comment lines, no token)"
# paths of this host in what was built or collected here (the bundle's own files are not ours to judge)
hits=$(cd "$work/verify" && grep -rlaF -e "$HOME" -e "$work" -e "$src" . 2>/dev/null | grep -v '^\./opt/anathema/' || true)
[ -z "$hits" ] || { echo "pack-from-bundle.sh: paths of this host are in:" >&2; echo "$hits" >&2; exit 1; }
echo "no path of this host in the image outside the bundle's files"
cat "$work/verify/etc/anathema/versions.json"

say "sizes and sums"
(cd "$dist" && ls -l vmlinuz initramfs.img wifi.sqfs anathema-installer.efi anathema-installer-safe.efi anathema-installer.img | awk '{printf "%10.1f MiB  %s\n", $5 / 1048576, $9}')
(cd "$dist" && sha256sum anathema-installer.efi anathema-installer-safe.efi anathema-installer.img > SHA256SUMS && cat SHA256SUMS)
echo "Anathema $release (engine: bundle $bundlever, as it is), installer $commit, kernel $(ls "$out/target/lib/modules"), image id $id"
