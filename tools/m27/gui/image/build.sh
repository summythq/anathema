#!/bin/sh
# Builds the installer's boot image: one EFI program for PXE and USB, the firmware pack, and a USB stick image.
#
#   build.sh WORK --bundle anathema-beta1-linux-x86_64.tar.gz [--libcxx DIR] [--cmdline "..."] [--dev-rt]
#            [--metal DIR | --no-metal]
#
# WORK is a scratch folder (about 15 GB; not /tmp). Everything fetched is pinned by hash: Buildroot by this
# script, every package by Buildroot. The bundle is the Linux core bundle of a release: the loader, the kexts and
# the companion app are taken from it; the core, the translator and its runtime are built from this checkout,
# so they match each other. Needs: a Linux host with gcc, make, rustup (target x86_64-unknown-linux-musl and
# x86_64-unknown-uefi), clang (only to build the translator's runtime objects, never shipped), python3, cpio,
# zstd, squashfs-tools, mtools, binutils. Nothing here needs root.
# The Metal layer (AnathemaMetal.bundle and anathema-vulkan-macos-x86_64.tar.gz, about 35 MB) comes from the
# bundle's assets, or from --metal DIR (tools/m27/metal/assets.sh DIR builds both on Linux); the core puts it into
# every system it installs. --no-metal makes an image whose systems get no Metal.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
repo=$(cd "$here/../../../.." && pwd)
work=$(realpath "${1:?usage: build.sh WORK --bundle BUNDLE.tar.gz}")
shift
bundle= libcxx= cmdline= devrt= metal= nometal=
while [ $# -gt 0 ]; do
	case $1 in
	--bundle) bundle=$(realpath "$2"); shift 2 ;;
	--libcxx) libcxx=$(realpath "$2"); shift 2 ;;
	--cmdline) cmdline=$2; shift 2 ;;
	--dev-rt) devrt=1; shift ;;
	--metal) metal=$(realpath "$2"); shift 2 ;;
	--no-metal) nometal=1; shift ;;
	*) echo "build.sh: unknown option $1" >&2; exit 2 ;;
	esac
done
[ -f "$bundle" ] || { echo "build.sh: --bundle names the Linux core bundle of a release" >&2; exit 2; }
jobs=${JOBS:-8}
BR_VERSION=2026.11
BR_SHA256=55ca95e9c864403ebd87e346110a68d8c079644e9922cd886872674e4797d616
br=$work/buildroot-$BR_VERSION
out=$work/br-out
stage=$work/stage
dist=$work/dist
say() { printf '\n== %s\n' "$*"; }

say "Buildroot $BR_VERSION"
mkdir -p "$work/dl"
if [ ! -d "$br" ]; then
	[ -f "$work/dl/buildroot-$BR_VERSION.tar.xz" ] || curl -sSL -o "$work/dl/buildroot-$BR_VERSION.tar.xz" "https://buildroot.org/downloads/buildroot-$BR_VERSION.tar.xz"
	echo "$BR_SHA256  $work/dl/buildroot-$BR_VERSION.tar.xz" | sha256sum -c -
	tar -xf "$work/dl/buildroot-$BR_VERSION.tar.xz" -C "$work"
fi
export BR2_DL_DIR=$work/dl
[ -f "$out/.config" ] || nice -n 15 make -C "$br" O="$out" BR2_EXTERNAL="$here" anathema_installer_defconfig
nice -n 15 make -C "$br" O="$out" BR2_EXTERNAL="$here" BR2_JLEVEL="$jobs"
kver=$(ls "$out/target/lib/modules")
kbuild=$(ls -d "$out"/build/linux-[0-9]*)
fwsrc=$(ls -d "$out"/build/linux-firmware-*)

# what this image is, for the About window and bug reports: the release from the bundle's own description, the
# commit and date of this checkout (the date of the commit, so the same checkout gives the same image)
info=$(tar -xzOf "$bundle" --wildcards '*/BUILD-INFO.txt' 2>/dev/null | head -1)
release=$(printf '%s' "$info" | sed -n 's/^Anathema \([^ ]*\) core bundle.*/\1/p')
bundlever=$(printf '%s' "$info" | sed -n 's/^Anathema [^ ]* core bundle (\([^)]*\)).*/\1/p')
[ -n "$release" ] || release=$(basename "$bundle" .tar.gz)
contains=$(grep -v '^#' "$here/engine.txt" | head -1)
commit=$(git -C "$repo" rev-parse --short=12 HEAD)$(git -C "$repo" diff --quiet HEAD -- . 2>/dev/null || echo "+changes")
export ANATHEMA_INSTALLER_COMMIT=$commit ANATHEMA_BUILD_DATE=$(git -C "$repo" log -1 --format=%cs)

say "our programs (static, musl)"
gcc=$out/host/bin/x86_64-linux-gcc
export CC_x86_64_unknown_linux_musl=$gcc AR_x86_64_unknown_linux_musl=$out/host/bin/x86_64-linux-ar
t=x86_64-unknown-linux-musl
(cd "$repo/tools/m27/gui" && CARGO_TARGET_DIR=$work/target-gui nice -n 15 cargo build -j"$jobs" --release --target $t)
(cd "$repo" && CARGO_TARGET_DIR=$work/target-core nice -n 15 cargo build -j"$jobs" --release --target $t -p anathema-core)
(cd "$repo/tools/m27/aot" && CARGO_TARGET_DIR=$work/target-aot nice -n 15 cargo build -j"$jobs" --release --features cranelift --target $t)
# the same translator for this host, to build its runtime objects with (they are Mach-O objects for macOS, made by
# the host's clang; the compiler itself does not go into the image)
(cd "$repo/tools/m27/aot" && CARGO_TARGET_DIR=$work/target-aot nice -n 15 cargo build -j"$jobs" --release --features cranelift)

say "assets: loader, kexts and companion app from the bundle; translator and runtime from this checkout"
rm -rf "$stage"
mkdir -p "$stage/ours/opt/anathema" "$stage/ours/usr/bin" "$stage/ours/etc/anathema" "$stage/bundle" "$dist"
tar -xzf "$bundle" -C "$stage/bundle" --strip-components=1
assets=$stage/ours/opt/anathema/assets
mkdir -p "$assets"
for f in BOOTX64.EFI Anathema.app; do cp -a "$stage/bundle/assets/$f" "$assets/"; done
cp -a "$stage/bundle"/assets/Anathema*.kext "$assets/"
# the Metal layer (crates/anathema-core payload.rs: GPU_VULKAN, GPU_METAL)
[ -n "$metal" ] || metal=$stage/bundle/assets
if [ -f "$metal/anathema-vulkan-macos-x86_64.tar.gz" ] && [ -f "$metal/AnathemaMetal.bundle/Contents/Info.plist" ]; then
	cp -a "$metal/AnathemaMetal.bundle" "$metal/anathema-vulkan-macos-x86_64.tar.gz" "$assets/"
	echo "Metal layer: from $metal ($(du -sk "$assets/AnathemaMetal.bundle" "$assets/anathema-vulkan-macos-x86_64.tar.gz" | awk '{s+=$1} END {print int(s/1024)}') MB)"
elif [ -n "$nometal" ]; then
	echo "Metal layer: left out (--no-metal); the systems this image installs get no Metal"
else
	echo "build.sh: no Metal layer in $metal (AnathemaMetal.bundle, anathema-vulkan-macos-x86_64.tar.gz)." >&2
	echo "          Build it with tools/m27/metal/assets.sh DIR and pass --metal DIR, or say --no-metal" >&2
	exit 1
fi
[ ! -d "$stage/bundle/LICENSES" ] || cp -a "$stage/bundle/LICENSES" "$stage/ours/opt/anathema/"
# this checkout's programs, the installer too; a bundle can carry an older list
install -D -m 644 "$repo/THIRD_PARTY_CRATES.txt" "$stage/ours/opt/anathema/LICENSES/THIRD_PARTY_CRATES.txt"
install -m 755 "$work/target-aot/$t/release/m27aot" "$assets/m27aot"
if [ -n "$libcxx" ]; then export M27AOT_LIBCXX_INC=$libcxx; fi
"$work/target-aot/release/m27aot" --build-rt "$assets/rt" --sdkfree
if [ -f "$assets/rt/rt.manifest" ]; then
	echo "runtime objects: with a manifest"
elif [ -n "$devrt" ]; then
	# Without the manifest of a release build the core must be told to accept these runtime objects
	# (build --allow-dev-rt). That skips a check of what goes into every translated program, so it is for test
	# images only, asked for by name, and the installer says so in its log.
	echo "dev" > "$stage/ours/etc/anathema/dev-rt"
	echo "runtime objects: no manifest; this is a TEST image (the core will run with --allow-dev-rt)"
else
	echo "build.sh: the runtime objects have no manifest (tools/m27/rt-manifest.sh makes one for a release)." >&2
	echo "          For a test image, say so: --dev-rt" >&2
	exit 1
fi
printf '{"release": "%s", "bundle": "%s", "engine_commit": "%s", "engine_contains": "%s"}\n' "$release" "${bundlever:-not recorded}" "$commit" "$contains" > "$stage/ours/etc/anathema/versions.json"
install -m 755 "$work/target-core/$t/release/anathema-core" "$stage/ours/opt/anathema/anathema-core"
install -m 755 "$work/target-gui/$t/release/anathema-installer" "$stage/ours/usr/bin/anathema-installer"
install -m 755 "$work/target-gui/$t/release/anathema-fake-core" "$stage/ours/usr/bin/anathema-fake-core"

say "firmware newer than the pinned release (board/firmware-extra.txt), by commit and sha256"
mkdir -p "$work/dl/fwextra"
grep -v '^#' "$here/board/firmware-extra.txt" | while read -r name commit sha lic; do
	[ -n "$name" ] || continue
	f=$work/dl/fwextra/$(basename "$name")
	[ -f "$f" ] && [ "$(sha256sum "$f" | cut -d' ' -f1)" = "$sha" ] && continue
	curl -sSL -A curl -o "$f" "https://git.kernel.org/pub/scm/linux/kernel/git/firmware/linux-firmware.git/plain/$name?id=$commit"
	[ "$(sha256sum "$f" | cut -d' ' -f1)" = "$sha" ] || { echo "build.sh: $name is not the pinned file" >&2; exit 1; }
done

say "firmware: what the built drivers ask for, within what Ubuntu ships"
python3 "$here/board/firmware.py" --modules "$out/target/lib/modules" --kernel-build "$kbuild" --linux-firmware "$fwsrc" \
	--ubuntu-list "$here/board/ubuntu/firmware-files.txt" --target "$out/target" \
	--base "$stage/ours" --wifi "$stage/pack" --extra "$work/dl/fwextra" --report "$dist/firmware-report.json" --check

say "the firmware pack"
rm -f "$dist/wifi.sqfs"
SOURCE_DATE_EPOCH=0 nice -n 15 mksquashfs "$stage/pack" "$dist/wifi.sqfs" -noappend -no-progress -all-root -comp xz -b 1M -processors "$jobs" > /dev/null
# the start-up reads it off the stick and checks it (board/overlay/etc/anathema/rc)
sha256sum "$dist/wifi.sqfs" | cut -d' ' -f1 > "$stage/ours/etc/anathema/pack.sha256"

say "the initramfs"
# the image knows itself by this id; the stick carries the same one, and that is how the boot medium is found
id=$( (cat "$out/images/rootfs.cpio"; find "$stage/ours" -type f | sort | xargs cat) | sha256sum | cut -c1-16)
echo "$id" > "$stage/ours/etc/anathema/image-id"
(cd "$stage/ours" && find . | sort | cpio -o -H newc -R 0:0 --quiet) > "$stage/ours.cpio"
cat "$out/images/rootfs.cpio" "$stage/ours.cpio" | nice -n 15 zstd -19 -T"$jobs" -q -f -o "$dist/initramfs.img"
cp "$out/images/bzImage" "$dist/vmlinuz"

say "the EFI program"
(cd "$repo/tools/m27/gui/stub" && CARGO_TARGET_DIR=$work/target-stub nice -n 15 cargo build -j"$jobs" --release --target x86_64-unknown-uefi)
# (as in chooser/README.md: the same source gives the same file, so the one that ships can be compared with the one tested)
(cd "$repo/tools/m27/gui/chooser" && RUSTFLAGS="-Clink-arg=/Brepro -Clink-arg=/DEBUG:NONE --remap-path-prefix=$repo=/anathema --remap-path-prefix=${CARGO_HOME:-$HOME/.cargo}=/cargo --remap-path-prefix=${RUSTUP_HOME:-$HOME/.rustup}=/rustup" \
	CARGO_TARGET_DIR=$work/target-menu nice -n 15 cargo build -j"$jobs" --release --locked --target x86_64-unknown-uefi)
# the start menu the installer puts on the boot partition beside another system
install -D -m 644 "$work/target-menu/x86_64-unknown-uefi/release/anathema-start-menu.efi" "$stage/ours/usr/share/anathema/start-menu.efi"
base_cmdline="quiet loglevel=3 vt.global_cursor_default=0 console=tty0 $cmdline"
python3 "$here/mkefi.py" --stub "$work/target-stub/x86_64-unknown-uefi/release/anathema-stub.efi" --kernel "$dist/vmlinuz" \
	--initrd "$dist/initramfs.img" --cmdline "$base_cmdline" --out "$dist/anathema-installer.efi"

say "the USB stick image"
# The same program with safe mode switched on from the start, for a network boot (from a USB drive the S key at
# start-up does it): for PCs that freeze or show nothing with the usual kernel arguments.
python3 "$here/mkefi.py" --in "$dist/anathema-installer.efi" --out "$dist/anathema-installer-safe.efi" \
	--add-cmdline "i8042.nopnp i8042.reset pcie_aspm=off nvme_core.default_ps_max_latency_us=0 anathema.safe"
python3 "$here/mkimage.py" --efi "$dist/anathema-installer.efi" --pack "$dist/wifi.sqfs" --id "$id" \
	--licenses "$stage/pack/lib/firmware/LICENSES" --out "$dist/anathema-installer.img"

say "sizes"
(cd "$dist" && ls -l vmlinuz initramfs.img wifi.sqfs anathema-installer.efi anathema-installer.img | awk '{printf "%10.1f MiB  %s\n", $5 / 1048576, $9}')
echo "Anathema $release (parts from bundle ${bundlever:-?}), engine and installer $commit ($contains), kernel $kver, image id $id"
(cd "$dist" && sha256sum anathema-installer.efi anathema-installer.img > SHA256SUMS)
