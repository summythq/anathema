#!/bin/bash
# Rebuilds xcp3.bin from tools/xcp/loadkexts.c and compares it with the committed
# crates/anathema-setup/assets/xcp3.bin. The blob is compiled code, so the match depends on the compiler:
# the committed one is built with clang 23 (CC=... to choose another). Runs loadkexts_test.c first (Linux).
set -e
HERE=$(cd "$(dirname "$0")" && pwd)
TMP=$(mktemp -d)
trap 'rm -rf "$TMP"' EXIT
${CC:-clang} -w -o "$TMP/test" "$HERE/loadkexts_test.c" && "$TMP/test"
"$HERE/mkxcp.sh" "$TMP" >/dev/null
if cmp -s "$TMP/xcp3.bin" "$HERE/../../crates/anathema-setup/assets/xcp3.bin"; then
  echo "xcp3.bin matches loadkexts.c ($(${CC:-clang} --version | head -1))"
else
  echo "xcp3.bin does not match a build of loadkexts.c with $(${CC:-clang} --version | head -1)" >&2
  exit 1
fi
