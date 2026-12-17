#!/usr/bin/env bash
# Builds the Linux app folder: anathema-installer with anathema-core and assets next to it, taken from the pinned
# team-built bundle (core, m27aot, the Mac-built runtime, loader and kexts for macOS 27.3, 26C62).
#
#   installers/linux/package.sh --bundle anathema-beta1-linux-x86_64.tar.gz [--debug]
#
# Output: $CARGO_TARGET_DIR (default installers/linux/target)/package/anathema-installer-linux-VERSION/ and
# Anathema-linux-VERSION.tar.gz beside it.
set -euo pipefail

# the same pin as installers/windows/Bridge/src/wsl.rs (CI packages a stand-in bundle to check the layout)
sha=${ANATHEMA_TEST_BUNDLE_SHA:-22227adf6f9d56e240820e3760735165854f2d712b6e04371ddae3156014d3ed}
here=$(cd -- "$(dirname -- "$0")" && pwd)
bundle= profile=release
while (($#)); do
    case $1 in
        --bundle) bundle=${2:?--bundle needs a file}; shift 2 ;;
        --debug) profile=debug; shift ;;
        *) echo "usage: package.sh --bundle FILE [--debug]" >&2; exit 2 ;;
    esac
done
[[ -f $bundle ]] || { echo "usage: package.sh --bundle FILE [--debug]" >&2; exit 2; }
echo "$sha  $bundle" | sha256sum -c --quiet || { echo "the bundle is not the pinned one" >&2; exit 1; }

target=${CARGO_TARGET_DIR:-$here/target}
mkdir -p "$target/package"
work=$(mktemp -d "$target/package/unpack.XXXXXX")
trap 'rm -rf -- "$work"' EXIT
tar --no-same-owner -xzf "$bundle" -C "$work"
src=$work/anathema-beta1
commit=$(grep -oE -m1 '[0-9a-f]{40}' "$src/BUILD-INFO.txt")

flags=(--manifest-path "$here/Cargo.toml")
[[ $profile == release ]] && flags+=(--release)
ANATHEMA_CORE_VERSION=$commit ANATHEMA_ASSETS_VERSION=$commit CARGO_TARGET_DIR=$target cargo build "${flags[@]}"

version=$(sed -n 's/^version = "\(.*\)"/\1/p' "$here/Cargo.toml")
name=anathema-installer-linux-$version
out=$target/package/$name
rm -rf -- "$out"
mkdir -p "$out"
install -m755 "$target/$profile/anathema-installer" "$src/anathema-core" "$out/"
cp -a "$src/assets" "$src/BUILD-INFO.txt" "$out/"
cp -a "$here/dist" "$out/dist"
rm -f "$out/dist/make_icons.py"
# our licence; the core's notices, then those of the crates this app links
mkdir "$out/LICENSES"
cp "$here/../../LICENSE" "$out/LICENSES/LICENSE"
{ "$src/anathema-core" licenses && echo && cat "$here/THIRD_PARTY.md"; } > "$out/LICENSES/THIRD_PARTY.txt"
tar -czf "$target/package/Anathema-linux-$version.tar.gz" -C "$target/package" "$name"
"$here/../check-licenses.sh" "$target/package/Anathema-linux-$version.tar.gz" >&2
echo "$out"
