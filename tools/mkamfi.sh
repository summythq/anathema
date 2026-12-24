#!/bin/bash
# Builds crates/anathema-xboot/src/amfi_trace.bin from tools/amfi_trace.c, the AMFI interface call log (boot arg
# anx_amfi_trace=1; header at 0, entry at 0x80). With --check only compares: the blob is compiled code, so the match
# depends on the compiler (the committed one: clang 23; CC=... to choose another). Extra compiler flags: AMFI_CFLAGS.
# Output elsewhere: OUT=file. The AMFI rules themselves are AnathemaAMFI's (tools/m27/kext/AnathemaAMFI/amfi_rules.c).
set -e
HERE=$(cd "$(dirname "$0")" && pwd)
NAME=${NAME:-amfi_trace}
BIN=$HERE/../crates/anathema-xboot/src/$NAME.bin
TMP=$(mktemp -d)
trap 'rm -rf "$TMP"' EXIT
${CC:-clang} -target x86_64-unknown-linux-gnu -Os -ffreestanding -fpie -fno-stack-protector -mno-red-zone \
  -mgeneral-regs-only -fcf-protection=none -fno-asynchronous-unwind-tables -fno-unwind-tables $AMFI_CFLAGS \
  -c "$HERE/$NAME.c" -o "$TMP/a.o"
python3 -I "$HERE/xcp/xcplink.py" "$TMP/a.o" "$TMP/a.bin" --at .head=0 --at .text.entry=0x80 --max "${MAX:-0x800}"
if [ "$1" = --check ]; then
  cmp "$TMP/a.bin" "$BIN" && echo "$NAME.bin matches $NAME.c"
else
  cp "$TMP/a.bin" "${OUT:-$BIN}"
  stat -c '%s bytes' "${OUT:-$BIN}" 2>/dev/null || stat -f '%z bytes' "${OUT:-$BIN}"
fi
