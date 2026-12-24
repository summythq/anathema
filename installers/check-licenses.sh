#!/usr/bin/env bash
# Fails unless a download carries its licences: ours, the list of the Rust crates' licences exactly as it is in this
# checkout, and in the apps also THIRD_PARTY.txt (the terminal version, Anathema-flash-*, has no other parts).
#   installers/check-licenses.sh Anathema-linux-X.tar.gz | Anathema-windows-x64-X.zip | Anathema.app | ...
set -euo pipefail

pkg=${1:?usage: check-licenses.sh TARBALL|ZIP|APP}
list=$(cd -- "$(dirname -- "$0")/.." && pwd)/THIRD_PARTY_CRATES.txt
tmp=$(mktemp -d)
trap 'rm -rf -- "$tmp"' EXIT
case $pkg in
    *.app) top=$pkg ;;
    *.tar.gz) tar -xzf "$pkg" -C "$tmp"; top=$tmp ;;
    *.zip) unzip -q "$pkg" -d "$tmp"; top=$tmp ;;
    *) echo "check-licenses: not a .app, .tar.gz or .zip: $pkg" >&2; exit 2 ;;
esac
found=$(find "$top" -type f -name THIRD_PARTY_CRATES.txt)
[ -f "$found" ] || { echo "check-licenses: $pkg lacks THIRD_PARTY_CRATES.txt (or has it more than once)" >&2; exit 1; }
cmp "$list" "$found" >&2 || { echo "check-licenses: $pkg has another THIRD_PARTY_CRATES.txt than this checkout" >&2; exit 1; }
files=(LICENSE THIRD_PARTY.txt)
case ${pkg##*/} in Anathema-flash-*) files=(LICENSE) ;; esac
for f in "${files[@]}"; do
    [ -s "$(dirname "$found")/$f" ] || { echo "check-licenses: $pkg lacks $f" >&2; exit 1; }
done
echo "check-licenses: $pkg ok"
