#!/bin/bash
# SPDX-License-Identifier: MIT
# sincos_cube.sh AIR2SPV: sincos is a sine and a stored cosine, and a write to a cube takes (x, y, face). Needs llvm-as
# and the SPIR-V tools.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd) t=$(mktemp -d); trap 'rm -rf "$t"' EXIT
llvm-as "$here/sincos_cube.ll" -o "$t/k.air"
"$1" "$t/k.air" k -o "$t/k.spv"
spirv-val --target-env vulkan1.3 "$t/k.spv"; spirv-dis --no-color "$t/k.spv" > "$t/k.txt"
grep -qE 'OpExtInst %float %[0-9]+ Sin ' "$t/k.txt"
grep -qE 'OpExtInst %float %[0-9]+ Cos ' "$t/k.txt"
grep -qE 'OpCompositeConstruct %v3uint ' "$t/k.txt"
echo "sincos and cube writes: ok"
