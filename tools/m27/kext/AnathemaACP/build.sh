#!/bin/bash
# builds AnathemaACP.kext (x86_64) against the SDK's Kernel.framework headers
#   AMD ACP PDM microphone, boot-arg anacp=1 (read-only) or anacp=2 (capture). Not run on the laptop.
set -e
cd "$(dirname "$0")"
SDK=$(xcrun --sdk macosx --show-sdk-path); H=$SDK/System/Library/Frameworks/Kernel.framework/Headers
F="-arch x86_64 -mkernel -fno-builtin -nostdinc -I$H -DKERNEL -DKERNEL_PRIVATE -DAPPLE -DNeXT -mmacosx-version-min=12.0 -O2 -Wall"
X="-fapple-kext -std=gnu++17 -fno-rtti -fno-exceptions -Wno-unused-parameter -Wno-deprecated-declarations -Wno-inconsistent-missing-override -Wno-#warnings"
SOURCES=AnathemaACP
O=
for s in $SOURCES; do clang++ $F $X -c $s.cpp -o $s.o; O="$O $s.o"; done
clang $F -c info.c -o info.o
clang $F -c kmod_glue.c -o kmod_glue.o
clang++ -arch x86_64 -mmacosx-version-min=12.0 -nostdlib -Xlinker -kext -Xlinker -export_dynamic $O info.o kmod_glue.o -o AnathemaACP
rm -rf AnathemaACP.kext && mkdir -p AnathemaACP.kext/Contents/MacOS
cp Info.plist AnathemaACP.kext/Contents/
cp AnathemaACP AnathemaACP.kext/Contents/MacOS/
rm -f $O info.o kmod_glue.o AnathemaACP
