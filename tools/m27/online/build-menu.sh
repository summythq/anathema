#!/bin/bash
# Same checkout, locked dependencies and reproducible flags as gui/image/build.sh.
set -euo pipefail
repo=$(cd "$(dirname "$0")/../../.." && pwd)
out=$(realpath -m "$1")
cd "$repo/tools/m27/gui/chooser"
export RUSTFLAGS="-Clink-arg=/Brepro -Clink-arg=/DEBUG:NONE --remap-path-prefix=$repo=/anathema --remap-path-prefix=${CARGO_HOME:-$HOME/.cargo}=/cargo --remap-path-prefix=${RUSTUP_HOME:-$HOME/.rustup}=/rustup"
cargo build --release --locked --target x86_64-unknown-uefi --target-dir "$out/target-menu"
install -m 644 "$out/target-menu/x86_64-unknown-uefi/release/anathema-start-menu.efi" "$out/start-menu.efi"
