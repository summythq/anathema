#!/bin/bash
# Exercise the target layout without a KDK, Apple tools or a QEMU host.
set -euo pipefail
tmp=$(mktemp -d)
trap 'rm -rf -- "$tmp"' EXIT
WORK=$tmp/work
KDK_DIR="$tmp/custom kdk"
JOBS=1
. "$(dirname "$0")/config.sh"

expect_missing() {
    local message
    if message=$(require_target_kdk 2>&1); then
        die "accepted a target without $1"
    fi
    [[ $message == *"$1"* ]] || die "expected $1 in: $message"
}

lib=$KDK_DIR/k_$M27_KDK_BUILD/kdk_files/System/Library
mkdir -p "$lib/Kernels"
expect_missing "$lib/Kernels/kernel"
: > "$lib/Kernels/kernel"
expect_missing "$lib/Kernels/kernel"
printf 'fixture' > "$lib/Kernels/kernel"
expect_missing "$lib/Extensions"
mkdir "$lib/Extensions"
require_target_kdk
