#!/bin/bash
# builds AnathemaUCSI.kext (x86_64) against the SDK's Kernel.framework headers
#   Type-C port status over UCSI (ACPI \_SB.UBTC), boot-arg anucsi=1. Not run on the laptop.
set -e
cd "$(dirname "$0")"
SDK=$(xcrun --sdk macosx --show-sdk-path); H=$SDK/System/Library/Frameworks/Kernel.framework/Headers
F="-arch x86_64 -mkernel -fno-builtin -nostdinc -I$H -DKERNEL -DKERNEL_PRIVATE -DAPPLE -DNeXT -mmacosx-version-min=12.0 -O2 -Wall"
X="-fapple-kext -std=gnu++17 -fno-rtti -fno-exceptions -Wno-unused-parameter -Wno-deprecated-declarations -Wno-inconsistent-missing-override"
SOURCES=AnathemaUCSI
O=
for s in $SOURCES; do clang++ $F $X -c $s.cpp -o $s.o; O="$O $s.o"; done
clang $F -c info.c -o info.o
clang $F -c kmod_glue.c -o kmod_glue.o
clang++ -arch x86_64 -mmacosx-version-min=12.0 -nostdlib -Xlinker -kext -Xlinker -export_dynamic $O info.o kmod_glue.o -o AnathemaUCSI
rm -rf AnathemaUCSI.kext && mkdir -p AnathemaUCSI.kext/Contents/MacOS
cp Info.plist AnathemaUCSI.kext/Contents/
cp AnathemaUCSI AnathemaUCSI.kext/Contents/MacOS/
rm -f $O info.o kmod_glue.o AnathemaUCSI
