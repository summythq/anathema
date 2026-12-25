#!/bin/bash
# SPDX-License-Identifier: MIT
# bool_varying.sh AIR2SPV: bools between a vertex and a fragment function travel as unsigned integers (SPIR-V has no
# bool in an interface), flat in the fragment function. Needs llvm-as and the SPIR-V tools.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd) t=$(mktemp -d); trap 'rm -rf "$t"' EXIT
llvm-as "$here/bool_varying.ll" -o "$t/b.air"
"$1" "$t/b.air" vs -o "$t/vs.spv"
"$1" "$t/b.air" fs --vs "$t/b.air" vs -o "$t/fs.spv"
for s in vs fs; do spirv-val --target-env vulkan1.3 "$t/$s.spv"; spirv-dis --no-color "$t/$s.spv" > "$t/$s.txt"; done
[ "$(grep -c 'OpSelect' "$t/vs.txt")" = 2 ]        # out: 0 or 1
[ "$(grep -c 'Flat$' "$t/fs.txt")" = 2 ]
[ "$(grep -c 'OpINotEqual' "$t/fs.txt")" = 2 ]     # in: not 0
! grep -E 'OpTypePointer (Input|Output) %(bool|v2bool)' "$t/vs.txt" "$t/fs.txt"
echo "bool varyings: ok"
