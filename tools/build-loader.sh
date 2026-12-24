#!/bin/sh
# Builds the UEFI loader so that the same source gives the same file, wherever it is built: no time stamp, no debug
# id and no path of this computer goes into it (the flags of the start menu, tools/m27/gui/chooser).
#
#   tools/build-loader.sh [--src DIR] [more cargo build arguments]
#
# --src builds another checkout than the one this script is in. CARGO_TARGET_DIR is honoured, and flags already in
# RUSTFLAGS are kept.
set -eu
src=$(cd "$(dirname "$0")/.." && pwd)
if [ "${1-}" = --src ]; then
	src=$(cd "$2" && pwd)
	shift 2
fi
# one flag a line first: a path may have spaces in it
flags=$(printf '%s\n' ${RUSTFLAGS-} \
	-Clink-arg=/Brepro -Clink-arg=/DEBUG:NONE \
	"--remap-path-prefix=$src=/anathema" \
	"--remap-path-prefix=${CARGO_HOME:-$HOME/.cargo}=/cargo" \
	"--remap-path-prefix=${RUSTUP_HOME:-$HOME/.rustup}=/rustup" | tr '\n' '\037')
export CARGO_ENCODED_RUSTFLAGS="${flags%?}"
cd "$src"
exec cargo build --release --target x86_64-unknown-uefi -p anathema-xboot "$@"
