#!/usr/bin/env bash
# Fails unless a packaged installer carries its licences.
#   installers/check-licenses.sh Anathema-linux-X.tar.gz   (LICENSES/LICENSE and LICENSES/THIRD_PARTY.txt)
#   installers/check-licenses.sh Anathema.app              (Contents/Resources/LICENSE and THIRD_PARTY.txt)
set -euo pipefail

pkg=${1:?usage: check-licenses.sh TARBALL|APP}
tmp=$(mktemp -d)
trap 'rm -rf -- "$tmp"' EXIT
case $pkg in
    *.app) dir=$pkg/Contents/Resources ;;
    *.tar.gz)
        tar -xzf "$pkg" -C "$tmp"
        dir=$(find "$tmp" -maxdepth 2 -type d -name LICENSES | head -n 1)
        [ -n "$dir" ] || { echo "check-licenses: $pkg has no LICENSES folder" >&2; exit 1; } ;;
    *) echo "check-licenses: not a .app or .tar.gz: $pkg" >&2; exit 2 ;;
esac
for f in LICENSE THIRD_PARTY.txt; do
    [ -s "$dir/$f" ] || { echo "check-licenses: $pkg lacks $f" >&2; exit 1; }
done
echo "check-licenses: $pkg ok"
