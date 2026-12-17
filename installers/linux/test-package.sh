#!/usr/bin/env bash
# Runs package.sh on a stand-in bundle (the real one is large and not in git) and checks that the tarball carries
# the licences.
set -euo pipefail
here=$(cd -- "$(dirname -- "$0")" && pwd)
tmp=$(mktemp -d)
trap 'rm -rf -- "$tmp"' EXIT
mkdir -p "$tmp/anathema-beta1/assets"
printf '#!/bin/sh\necho "stand-in core licences"\n' > "$tmp/anathema-beta1/anathema-core"
chmod +x "$tmp/anathema-beta1/anathema-core"
echo "commit 0000000000000000000000000000000000000000" > "$tmp/anathema-beta1/BUILD-INFO.txt"
tar -czf "$tmp/bundle.tar.gz" -C "$tmp" anathema-beta1
sum=$(sha256sum "$tmp/bundle.tar.gz" | cut -d' ' -f1)
export CARGO_TARGET_DIR=${CARGO_TARGET_DIR:-$here/target}
ANATHEMA_TEST_BUNDLE_SHA=$sum "$here/package.sh" --bundle "$tmp/bundle.tar.gz" --debug
# and the check does fail when they are missing
tar -czf "$tmp/bare.tar.gz" -C "$tmp" anathema-beta1
if "$here/../check-licenses.sh" "$tmp/bare.tar.gz" 2>/dev/null; then echo "check-licenses passed a bare tarball" >&2; exit 1; fi
