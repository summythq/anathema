#!/bin/bash
# The two programs the text installer takes from the graphical one: anathema-boot (tools/m27/gui/installer) and the
# start menu (tools/m27/gui/chooser), built as tools/m27/gui/image/build.sh builds them. No root needed; rustup with
# the targets x86_64-unknown-linux-musl and x86_64-unknown-uefi.
# usage: tools.sh OUT_DIR
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
repo=$(cd "$here/../../.." && pwd)
out=${1:?tools.sh OUT_DIR}
mkdir -p "$out"
out=$(realpath "$out")
CARGO_TARGET_DIR="$out/target-boot" cargo build --release --locked --target x86_64-unknown-linux-musl \
    --manifest-path "$repo/tools/m27/gui/Cargo.toml" --bin anathema-boot
(cd "$repo/tools/m27/gui/chooser" && RUSTFLAGS="-Clink-arg=/Brepro -Clink-arg=/DEBUG:NONE --remap-path-prefix=$repo=/anathema --remap-path-prefix=${CARGO_HOME:-$HOME/.cargo}=/cargo --remap-path-prefix=${RUSTUP_HOME:-$HOME/.rustup}=/rustup" \
    CARGO_TARGET_DIR="$out/target-menu" cargo build --release --locked --target x86_64-unknown-uefi)
cp "$out/target-boot/x86_64-unknown-linux-musl/release/anathema-boot" "$out/anathema-boot"
cp "$out/target-menu/x86_64-unknown-uefi/release/anathema-start-menu.efi" "$out/start-menu.efi"
