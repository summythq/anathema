#!/bin/bash
# cost.sh WORKDIR: times the converter on SwiftUI values, x86_64 (through Rosetta on Apple silicon).
set -e
here=$(cd "$(dirname "$0")" && pwd); w=$1; mkdir -p "$w"; t=x86_64-apple-macos14
clang -target $t -O2 -I"$here" -c "$here/../../rt/aot_swlayout.c" -o "$w/swl.o"
clang -target $t -O2 -I"$here" -c "$here/bridge.c" -o "$w/bridge.o"
cp "$here/cost.swift" "$w/main.swift"
swiftc -O -suppress-warnings -swift-version 5 -target $t -import-objc-header "$here/bridge.h" "$w/main.swift" "$w/swl.o" "$w/bridge.o" -o "$w/cost"
"$w/cost"
