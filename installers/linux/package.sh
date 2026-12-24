#!/usr/bin/env bash
# Builds the Linux app folder: anathema-installer with the anathema-flash helper next to it, the polkit policy, the
# desktop file, the icons and the licences.
#
#   installers/linux/package.sh --flash PATH/TO/anathema-flash [--debug]
#
# `--flash` is the release build of the helper (cargo build --release -p anathema-flash). Output:
# $CARGO_TARGET_DIR (default installers/linux/target)/package/anathema-installer-linux-VERSION/ and
# Anathema-linux-VERSION.tar.gz beside it.
set -euo pipefail

here=$(cd -- "$(dirname -- "$0")" && pwd)
flash= profile=release
usage() { echo "usage: package.sh --flash PATH/TO/anathema-flash [--debug]" >&2; exit 2; }
while (($#)); do
    case $1 in
        --flash) flash=${2:?--flash needs a file}; shift 2 ;;
        --debug) profile=debug; shift ;;
        *) usage ;;
    esac
done
[[ -f $flash && -x $flash ]] || usage

target=${CARGO_TARGET_DIR:-$here/target}
flags=(--manifest-path "$here/Cargo.toml")
[[ $profile == release ]] && flags+=(--release)
CARGO_TARGET_DIR=$target cargo build "${flags[@]}"

version=$(sed -n 's/^version = "\(.*\)"/\1/p' "$here/Cargo.toml" | head -n 1)
name=anathema-installer-linux-$version
out=$target/package/$name
rm -rf -- "$out"
mkdir -p "$out"
install -m755 "$target/$profile/anathema-installer" "$out/"
install -m755 "$flash" "$out/anathema-flash"
cp -a "$here/dist" "$out/dist"
rm -f "$out/dist/make_icons.py"
# our licence, then the notices of the code in the app and in the helper
mkdir "$out/LICENSES"
cp "$here/../../LICENSE" "$out/LICENSES/LICENSE"
cat "$here/THIRD_PARTY.md" > "$out/LICENSES/THIRD_PARTY.txt"
cp "$here/../../THIRD_PARTY_CRATES.txt" "$out/LICENSES/"
tar -czf "$target/package/Anathema-linux-$version.tar.gz" -C "$target/package" "$name"
"$here/../check-licenses.sh" "$target/package/Anathema-linux-$version.tar.gz" >&2
echo "$out"
