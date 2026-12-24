#!/bin/bash
# build-linux.sh: air2spv (library + CLI) against the host's LLVM (llvm-config), for translator tests on Linux.
#   OUT (default ./out-linux), SPIRV_HEADERS (include dir with spirv/unified1/spirv.hpp), JOBS
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
OUT=${OUT:-$here/out-linux}
: "${SPIRV_HEADERS:?SPIRV_HEADERS=<SPIRV-Headers>/include}"
mkdir -p "$OUT"
CXX=${CXX:-clang++}
FLAGS="-std=c++17 -O2 -g -fPIC -Wall -Wno-unused-function $(llvm-config --cxxflags | sed 's/-fno-exceptions//; s/-std=c++[0-9]*//') -fexceptions -I$SPIRV_HEADERS"
objs=()
for s in spvbuilder translate passes cfg insts intrinsics air_intrinsics simd graphics textures; do
	"$CXX" $FLAGS -c "$here/$s.cpp" -o "$OUT/$s.o" &
	objs+=("$OUT/$s.o")
	[ $(jobs -r | wc -l) -ge ${JOBS:-8} ] && wait -n
done
"$CXX" $FLAGS -c "$here/cli.cpp" -o "$OUT/cli.o"
wait
"$CXX" -o "$OUT/air2spv" "$OUT/cli.o" "${objs[@]}" $(llvm-config --ldflags) -lLLVM
echo "built $OUT/air2spv"
