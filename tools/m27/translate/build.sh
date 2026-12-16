#!/bin/bash
# Builds anathema-translated and the stand-in stub for the x86_64 guest.
# Both are native x86_64: they have to run before anything has been translated.
# usage: build.sh OUTDIR
set -euo pipefail
out=${1:?usage: build.sh OUTDIR}
root=$(cd "$(dirname "$0")/../../.." && pwd)
mkdir -p "$out"
out=$(cd "$out" && pwd)
cd "$root"  # rust-toolchain.toml is picked by the current folder
cargo build --release --target x86_64-apple-darwin -p anathema-translate --manifest-path "$root/Cargo.toml"
cp "${CARGO_TARGET_DIR:-$root/target}/x86_64-apple-darwin/release/anathema-translated" "$out/"
xcrun swiftc -O -target x86_64-apple-macos27.0 -o "$out/translate-stub" "$root/tools/m27/translate/stub/main.swift"
strip "$out/translate-stub"
codesign -s - -f "$out/anathema-translated" "$out/translate-stub"
