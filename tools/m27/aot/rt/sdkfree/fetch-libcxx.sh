#!/bin/bash
# Fetch LLVM's libc++ headers (Apache-2.0 with LLVM exception, not Apple code) for building rt/aot_cxx.cpp
# without the macOS SDK. The version must match the libc++ of the macOS being targeted: its _LIBCPP_VERSION
# (220106 = LLVM 22.1.6) is part of the mangled names (B9nqn220106) the arm binaries import.
#   usage: fetch-libcxx.sh DIR [llvm-tag]      then: export M27AOT_LIBCXX_INC=DIR/v1
set -euo pipefail
D=${1:?usage: fetch-libcxx.sh DIR [llvm-tag]}
TAG=${2:-llvmorg-22.1.6}
HERE=$(cd "$(dirname "$0")" && pwd)
test ! -e "$D" || { echo "$D exists"; exit 1; }
mkdir -p "$D"
git clone -q --depth 1 --filter=blob:none --sparse --branch "$TAG" https://github.com/llvm/llvm-project.git "$D/src"
git -C "$D/src" sparse-checkout set libcxx/include libcxx/vendor
cp -R "$D/src/libcxx/include" "$D/v1"
cp "$D/src/libcxx/vendor/llvm/default_assertion_handler.in" "$D/v1/__assertion_handler"
cp "$HERE/libcxx/__config_site" "$D/v1/__config_site"
echo "export M27AOT_LIBCXX_INC=$D/v1"
