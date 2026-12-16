#!/bin/bash
# build-darwin.sh [OUT]: m27aot for x86_64 macOS, built on Linux (no Mac, no SDK), with the Cranelift backend, so it can
# run inside a macOS guest that has no compiler. Needs: rustup target add x86_64-apple-darwin, ld64.lld (LLVM's lld),
# llvm-nm. Two links: the first with dynamic lookup to list what the objects import from libSystem, then a libSystem stub
# (stubs/libSystem.tbd, our own text) with exactly those names, and the real link with two-level binds.
# Put the runtime objects (m27aot --build-rt DIR) beside it as rt/: m27aot finds them there.
# The result is signed ad hoc with m27aot's own signer (a host build of it): ld64.lld leaves x86_64 output unsigned,
# and an unsigned x86_64 program hung on exec under Rosetta on a real Mac.
set -euo pipefail
X=$(cd "$(dirname "$0")" && pwd); A=$(dirname "$X")
: "${CARGO_TARGET_DIR:=$A/target}"; export CARGO_TARGET_DIR
OUT=${1:-$CARGO_TARGET_DIR/x86_64-apple-darwin/release/m27aot}
mkdir -p "$X/stubs"
stub() { # names...
  { echo "--- !tapi-tbd"; echo "tbd-version: 4"; echo "targets: [ x86_64-macos ]"; echo "install-name: '/usr/lib/libSystem.B.dylib'"
    echo "current-version: 1351"; echo "exports:"; echo "  - targets: [ x86_64-macos ]"
    echo "    symbols: [ $(printf '%s\n' "$@" | paste -sd, | sed 's/,/, /g') ]"; echo "..."; } > "$X/stubs/libSystem.tbd"
  for l in c m iconv resolv pthread; do ln -sf libSystem.tbd "$X/stubs/lib$l.tbd"; done
}
stub _exit
B=$CARGO_TARGET_DIR/x86_64-apple-darwin/release/m27aot
build() { (cd "$A" && CARGO_TARGET_X86_64_APPLE_DARWIN_LINKER="$X/ld.sh" cargo build --release --features cranelift --target x86_64-apple-darwin "$@"); }
CROSS_UNDEF=1 build
mapfile -t names < <( (llvm-nm -u "$B"; echo dyld_stub_binder) | sort -u)
stub "${names[@]}"
touch "$A/src/main.rs"
build
[ "$B" = "$OUT" ] || cp "$B" "$OUT"
(cd "$A" && cargo build --release)
"$CARGO_TARGET_DIR/release/m27aot" --sign "$OUT" --ident m27aot
echo "built $OUT ($(llvm-nm -u "$OUT" | wc -l) imports from libSystem)"
