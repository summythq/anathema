#!/bin/bash
# builds AnathemaDmaProbe.kext (x86_64) against the SDK's Kernel.framework headers
set -e
cd "$(dirname "$0")"
SDK=$(xcrun --sdk macosx --show-sdk-path); H=$SDK/System/Library/Frameworks/Kernel.framework/Headers
F="-arch x86_64 -mkernel -fno-builtin -nostdinc -I$H -DKERNEL -DKERNEL_PRIVATE -DAPPLE -DNeXT -mmacosx-version-min=12.0 -O2 -Wall -Wno-deprecated-declarations"
clang++ $F -fapple-kext -std=gnu++17 -fno-rtti -fno-exceptions -c AnathemaDmaProbe.cpp -o p.o
clang $F -c info.c -o i.o
clang $F -c kmod_glue.c -o k.o
clang++ -arch x86_64 -mmacosx-version-min=12.0 -nostdlib -Xlinker -kext -Xlinker -export_dynamic p.o i.o k.o -o AnathemaDmaProbe
rm -rf AnathemaDmaProbe.kext && mkdir -p AnathemaDmaProbe.kext/Contents/MacOS
cp Info.plist AnathemaDmaProbe.kext/Contents/ && cp AnathemaDmaProbe AnathemaDmaProbe.kext/Contents/MacOS/
