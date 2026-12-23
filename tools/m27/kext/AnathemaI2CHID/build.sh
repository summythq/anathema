#!/bin/bash
# builds AnathemaI2CHID.kext (x86_64) against the SDK's Kernel.framework headers
#   M27_AMP_FW_DIR=dir with the four Zenbook CS35L56 tuning files (amp_fw.py checks their SHA-256) builds them in for anamp=1/2;
#   without it the kext carries empty tables and anamp does nothing
set -e
cd "$(dirname "$0")"
SDK=$(xcrun --sdk macosx --show-sdk-path); H=$SDK/System/Library/Frameworks/Kernel.framework/Headers
F="-arch x86_64 -mkernel -fno-builtin -nostdinc -I$H -Istub -DKERNEL -DKERNEL_PRIVATE -DAPPLE -DNeXT -mmacosx-version-min=12.0 -O2 -Wall"
clang++ $F -fapple-kext -std=gnu++17 -fno-rtti -fno-exceptions -Wno-unused-parameter -Wno-deprecated-declarations -Wno-inconsistent-missing-override -c AnathemaI2CHID.cpp -o d.o
python3 amp_fw.py "${M27_AMP_FW_DIR:--}" amp_fw.c
clang $F -c amp_fw.c -o a.o
clang $F -c info.c -o i.o
clang $F -c kmod_glue.c -o k.o
clang++ -arch x86_64 -mmacosx-version-min=12.0 -nostdlib -Xlinker -kext -Xlinker -export_dynamic d.o a.o i.o k.o -o AnathemaI2CHID
rm -rf AnathemaI2CHID.kext && mkdir -p AnathemaI2CHID.kext/Contents/MacOS
cp Info.plist AnathemaI2CHID.kext/Contents/ && cp AnathemaI2CHID AnathemaI2CHID.kext/Contents/MacOS/
rm -f d.o a.o i.o k.o amp_fw.c AnathemaI2CHID
