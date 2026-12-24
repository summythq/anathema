#!/bin/bash
# The two-sided oracle, on an Apple silicon Mac with the Swift command line tools and Rosetta:
#   oracle.sh WORKDIR [SHAPES] [SEED]
# Builds the same generated Swift program for arm64 and x86_64, dumps every value natively on arm64, and checks the
# converter against those bytes in the x86_64 process. Leaves WORKDIR/fixture.txt.
set -e
here=$(cd "$(dirname "$0")" && pwd); w=$1; mkdir -p "$w/gen"
python3 "$here/gen.py" "$w/gen" "${2:-600}" "${3:-1}"
cp "$here/main.swift" "$w/gen/main.swift"
for a in arm64 x86_64; do
    t=$a-apple-macos14
    clang -target $t -O2 -Wall -I"$here" -c "$here/../../rt/aot_swlayout.c" -o "$w/swl.$a.o"
    clang -target $t -O2 -Wall -I"$here" -c "$here/bridge.c" -o "$w/bridge.$a.o"
    swiftc -O -swift-version 5 -suppress-warnings -target $t -num-threads 8 -module-name oracle -import-objc-header "$here/bridge.h" \
        "$w"/gen/*.swift "$w/swl.$a.o" "$w/bridge.$a.o" -o "$w/oracle.$a"
done
"$w/oracle.arm64" dump "$w/arm.txt"
"$w/oracle.x86_64" check "$w/arm.txt" "$w/fixture.txt" || bad=1
"$w/oracle.arm64" verify "$w/arm.txt.back" || bad=1
exit ${bad:-0}
