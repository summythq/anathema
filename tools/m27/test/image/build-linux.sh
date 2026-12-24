#!/bin/bash
# Step 1 of make-image.sh, on the Linux host: the loader, anathema-core and m27aot from W/bundle-build/src.
# build-linux.sh W        MUSL_GCC names a musl C compiler (Buildroot's x86_64-linux-gcc)
set -euo pipefail
W=$(realpath "$1")/bundle-build
gcc=${MUSL_GCC:?set MUSL_GCC to a musl gcc}
export CC_x86_64_unknown_linux_musl=$gcc AR_x86_64_unknown_linux_musl=${gcc%gcc}ar M27AOT_X86_FMA=0
export RUSTFLAGS="--remap-path-prefix=$W/src=/anathema --remap-path-prefix=$HOME/.cargo=/cargo --remap-path-prefix=$HOME/.rustup=/rustup --remap-path-prefix=$W=/work"
t=x86_64-unknown-linux-musl
cd $W/src
CARGO_TARGET_DIR=$W/target nice cargo build -j4 --release --locked --target x86_64-unknown-uefi -p anathema-xboot
CARGO_TARGET_DIR=$W/target nice cargo build -j4 --release --locked --target $t -p anathema-core
cd tools/m27/aot
CARGO_TARGET_DIR=$W/target-aot nice cargo build -j4 --release --features cranelift --target $t
echo BUILD-DONE
