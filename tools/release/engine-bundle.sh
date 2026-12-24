#!/usr/bin/env bash
# Makes a new engine bundle from an older one and this checkout: only anathema-core and the boot loader are built, the
# list of Rust crates is this checkout's, and every other file is carried over byte for byte. It lists what differs, and stops if the sources of anything it carries over
# have changed since the old bundle.
#
#   tools/release/engine-bundle.sh OLD.tar.gz NAME OUT_DIR      for example: bundle17.tar.gz bundle19 /tmp/b19
#
# Needs: a clean checkout, rust with x86_64-unknown-linux-musl and x86_64-unknown-uefi, and a musl C compiler named by
# CC_x86_64_unknown_linux_musl (Buildroot's x86_64-linux-gcc does).
set -euo pipefail
old=$(realpath "${1:?usage: engine-bundle.sh OLD.tar.gz NAME OUT_DIR}") name=${2:?} out=$(mkdir -p "${3:?}" && realpath "$3")
repo=$(cd "$(dirname "$0")/../.." && pwd)
t=x86_64-unknown-linux-musl
[ -z "$(git -C "$repo" status --porcelain)" ] || { echo "engine-bundle.sh: the checkout has changes" >&2; exit 1; }
commit=$(git -C "$repo" rev-parse HEAD)
rm -rf "$out/old" "$out/new"
mkdir -p "$out/old" "$out/new"
tar -xzf "$old" -C "$out/old" --no-same-owner
tar -xzf "$old" -C "$out/new" --no-same-owner
top=$(ls "$out/new")
b=$out/new/$top
was=$(head -1 "$b/BUILD-INFO.txt" | grep -o 'cut from [^ ]* [0-9a-f]\{40\}' | awk '{print $4}')
[ -n "$was" ] || { echo "engine-bundle.sh: the old bundle does not say which commit it was cut from" >&2; exit 1; }
# what is carried over must not have changed: the translator, its runtime, the kexts and the apps
changed=$(git -C "$repo" diff --name-only "$was" "$commit" -- tools/m27/aot tools/m27/kext apps/companion tools/m27/r273/usb/app)
[ -z "$changed" ] || { printf 'engine-bundle.sh: these sources changed since %s and this script does not build them:\n%s\n' "$was" "$changed" >&2; exit 1; }

export RUSTFLAGS="--remap-path-prefix=$repo=/anathema --remap-path-prefix=${CARGO_HOME:-$HOME/.cargo}=/cargo --remap-path-prefix=${RUSTUP_HOME:-$HOME/.rustup}=/rustup --remap-path-prefix=$out=/work"
(cd "$repo" && CARGO_TARGET_DIR=$out/target nice -n 15 cargo build -j2 --release --locked --target $t -p anathema-core)
(cd "$repo" && CARGO_TARGET_DIR=$out/target nice -n 15 cargo build -j2 --release --locked --target x86_64-unknown-uefi -p anathema-xboot)
# the list of crates is this checkout's: add-image.sh refuses a release with any other
[ ! -d "$b/LICENSES" ] || cp "$repo/THIRD_PARTY_CRATES.txt" "$b/LICENSES/THIRD_PARTY_CRATES.txt"
install -m 755 "$out/target/$t/release/anathema-core" "$b/anathema-core"
cp "$out/target/x86_64-unknown-uefi/release/anathema-xboot.efi" "$b/assets/BOOTX64.EFI"
(cd "$repo/tools/m27/gui/chooser" && CARGO_TARGET_DIR=$out/target-menu nice -n 15 cargo build -j2 --release --locked --target x86_64-unknown-uefi)

# the updater and the installer must still know the loader as ours, and never take the start menu for it
python3 - "$b/assets/BOOTX64.EFI" "$out/target-menu/x86_64-unknown-uefi/release/anathema-start-menu.efi" "$HOME" "$b/anathema-core" <<'PY'
import sys
loader, menu, home, core = sys.argv[1], sys.argv[2], sys.argv[3].encode(), sys.argv[4]
def is_loader(p):
    d = open(p, "rb").read()
    return d[:2] == b"MZ" and b"anathema-xboot: " in d and "\\anathema\\xkernel".encode("utf-16-le") in d
if not is_loader(loader): sys.exit("the new loader would not be recognised as ours")
if is_loader(menu): sys.exit("the start menu would be taken for the loader")
if b"anathema-start-menu" not in open(menu, "rb").read(): sys.exit("the start menu does not say what it is")
for p in (loader, core):
    if home in open(p, "rb").read(): sys.exit(f"{p} holds a path of this PC")
print("loader recognised, start menu not taken for it, no home path")
PY

sums=$(cd "$b" && { echo anathema-core; find assets -type f | sort; } | xargs sha256sum)
{
    echo "Anathema beta1 core bundle, $name, cut from release/0.1.1 $commit (from $(basename "$old"): anathema-core and the boot loader built again). Not yet published."
    echo "Built with path remapping, $(rustc -V). Files that differ are listed in CHANGED.txt; all others are the old bundle's, byte for byte."
    echo
    echo "$sums"
} > "$out/BUILD-INFO.txt"
cp "$out/BUILD-INFO.txt" "$b/BUILD-INFO.txt"
{
    echo "differs from $(basename "$old"), cut from $was:"
    (cd "$out/new/$top" && find . -type f ! -name BUILD-INFO.txt | sort) | while read -r f; do
        cmp -s "$out/old/$top/$f" "$b/$f" && continue
        case $f in
        ./anathema-core) why="sources: $(git -C "$repo" log --format=%h "$was..$commit" -- crates/anathema-core crates/anathema-media crates/anathema-rootapply crates/anathema-kc crates/anathema-setup crates/anathema-mediapack tools/m27/r273/pipeline | tr '\n' ' ')" ;;
        ./assets/BOOTX64.EFI) why="sources: $(git -C "$repo" log --format=%h "$was..$commit" -- crates/anathema-xboot | tr '\n' ' ')" ;;
        ./LICENSES/THIRD_PARTY_CRATES.txt) why="this checkout's list" ;;
        *) why="UNEXPECTED" ;;
        esac
        echo "  ${f#./}  ($why)"
    done
    (cd "$out/old/$top" && find . -type f) | while read -r f; do [ -e "$b/$f" ] || echo "  removed: ${f#./}"; done
} | tee "$out/CHANGED.txt"
! grep -q -e UNEXPECTED -e removed: "$out/CHANGED.txt" || { echo "engine-bundle.sh: a file differs that should not" >&2; exit 1; }
tar --owner=0 --group=0 --numeric-owner --sort=name -czf "$out/$name.tar.gz" -C "$out/new" "$top"
sha256sum "$out/$name.tar.gz"
