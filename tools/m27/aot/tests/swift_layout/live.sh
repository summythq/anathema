#!/bin/bash
# The converter in a real translated program, on an Apple silicon Mac: live.sh WORKDIR M27AOT RT-OBJS [SHAPES] [SEED]
# The arm64 program builds the values, m27aot translates it, and native x86_64 code (libSee, the Swift runtime) reads
# them, before and after conversion. What the native arm64 program reads is the truth.
set -e
here=$(cd "$(dirname "$0")" && pwd); w=$1; aot=$2; rt=$3; mkdir -p "$w/gen"
python3 "$here/gen.py" "$w/gen" "${4:-600}" "${5:-1}"
cp "$here/main.swift" "$w/gen/main.swift"
for a in arm64 x86_64; do
    t=$a-apple-macos14; mkdir -p "$w/$a"
    clang -target $t -O2 -Wall -I"$here" -c "$here/../../rt/aot_swlayout.c" -o "$w/$a/swl.o"
    clang -target $t -O2 -Wall -I"$here" -c "$here/bridge.c" -o "$w/$a/bridge.o"
    swiftc -O -swift-version 5 -enable-library-evolution -target $t -module-name See -parse-as-library -import-objc-header "$here/bridge.h" -emit-library \
        -emit-module -emit-module-path "$w/$a/See.swiftmodule" "$here/see.swift" "$w/$a/swl.o" "$w/$a/bridge.o" -o "$w/$a/libSee.dylib" \
        -Xlinker -install_name -Xlinker @rpath/libSee.dylib
done
swiftc -O -swift-version 5 -suppress-warnings -D LIVE -target arm64-apple-macos14 -num-threads 8 -module-name oracle -import-objc-header "$here/bridge.h" \
    "$w"/gen/*.swift -I "$w/arm64" -L "$w/arm64" -lSee -Xlinker -rpath -Xlinker @executable_path -o "$w/arm64/oracle"
"$w/arm64/oracle" say "$w/said.txt"
"$aot" "$w/arm64/oracle" -o "$w/x86_64/oracle" --work "$w/work" --rt-objs "$rt" --backend cranelift 2>&1 | grep -v 'patched\|have no room\|wrote' | sort | uniq -c | tail -12
codesign -s - -f "$w/x86_64/oracle" 2>/dev/null
# the program's witnesses called by native code; once more with the compact value witnesses that Apple's own programs are built with
for d in doors doorscvw; do
    t=14 f=; [ $d = doorscvw ] && t=26 f="-enable-experimental-feature LayoutStringValueWitnesses -enable-experimental-feature LayoutStringValueWitnessesInstantiation -Xfrontend -enable-layout-string-value-witnesses -Xfrontend -enable-layout-string-value-witnesses-instantiation -Xfrontend -force-struct-type-layouts"
    swiftc -O -swift-version 5 -suppress-warnings -target arm64-apple-macos$t $f -module-name doors -import-objc-header "$here/bridge.h" "$here/doors.swift" \
        -I "$w/arm64" -L "$w/arm64" -lSee -Xlinker -rpath -Xlinker @executable_path -o "$w/arm64/$d" || continue
    "$w/arm64/$d" > "$w/$d.want"
    "$aot" "$w/arm64/$d" -o "$w/x86_64/$d" --work "$w/work.$d" --rt-objs "$rt" --backend cranelift 2>&1 | grep 'swift functions\|convert values' || true
    echo "$d uses $(xcrun dyld_info -imports "$w/arm64/$d" | grep -c "swift_cvw\|swift_generic") compact witnesses"
    codesign -s - -f "$w/x86_64/$d" 2>/dev/null
    SWL_BT=1 M27AOT_SWIFT_LAYOUT=vv "$w/x86_64/$d" x86 > "$w/$d.got" 2> "$w/$d.err" || true
    if diff "$w/$d.want" "$w/$d.got"; then echo "$d: all $(wc -l < "$w/$d.want") lines as native arm64"; else echo "$d: WRONG"; tail -30 "$w/$d.err"; fi
    M27AOT_SWIFT_LAYOUT=0 "$w/x86_64/$d" x86 2>/dev/null | diff "$w/$d.want" - | grep -c '^<' | sed 's/$/ lines wrong with the hooks off/' || true
done
# outside: the program's own types left alone, its witnesses as they are; wrapped: as the runtime hooks do it
for m in outside wrapped; do
    [ $m = outside ] && on=0 || on=1
    echo "== $m"; : > "$w/$m.log"
    for _ in $(seq 400); do M27AOT_SWIFT_LAYOUT=$on "$w/x86_64/oracle" live "$w/said.txt" $m "$w/$m.log" 2>/dev/null && break; done 2>/dev/null
    awk '{ last[$1 " " $2 " " $3] = $4 } END { for (k in last) { split(k, f, " "); n[f[3] " " last[k]]++ } for (k in n) print n[k], k }' "$w/$m.log" | sort -k2
done
