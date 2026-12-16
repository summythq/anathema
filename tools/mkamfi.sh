#!/bin/bash
# Builds crates/anathema-xboot/src/amfi_entitlement.bin from tools/amfi_entitlement.c. With --check only compares: the
# blob is compiled code, so the match depends on the compiler (the committed one: clang 23; CC=... to choose another).
# Extra compiler flags: AMFI_CFLAGS. Output elsewhere: OUT=file.
set -e
HERE=$(cd "$(dirname "$0")" && pwd)
BIN=$HERE/../crates/anathema-xboot/src/amfi_entitlement.bin
TMP=$(mktemp -d)
trap 'rm -rf "$TMP"' EXIT
${CC:-clang} -target x86_64-unknown-linux-gnu -Os -ffreestanding -fpie -fno-stack-protector -mno-red-zone \
  -mgeneral-regs-only -fcf-protection=none -fno-asynchronous-unwind-tables -fno-unwind-tables $AMFI_CFLAGS \
  -c "$HERE/amfi_entitlement.c" -o "$TMP/a.o"
python3 -I "$HERE/xcp/xcplink.py" "$TMP/a.o" "$TMP/a.bin" --at .head=0 --max "${MAX:-0x7d0}"
if [ "$1" = --check ]; then
  cmp "$TMP/a.bin" "$BIN" && echo "amfi_entitlement.bin matches amfi_entitlement.c"
else
  cp "$TMP/a.bin" "${OUT:-$BIN}"
  stat -c '%s bytes' "${OUT:-$BIN}" 2>/dev/null || stat -f '%z bytes' "${OUT:-$BIN}"
fi
