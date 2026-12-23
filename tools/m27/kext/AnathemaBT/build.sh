#!/bin/bash
# builds AnathemaBT.kext (x86_64) against the SDK's Kernel.framework headers
#   MT7925 Bluetooth setup, boot-arg anbt=1 (read-only ids) or anbt=2 (firmware download, BT on). Not run on the chip.
#   M27_MT7925_BT_FW=/path/BT_RAM_CODE_MT7925_1_1_hdr.bin embeds the pinned firmware (fw_blob.py checks its SHA-256).
#   Without it the kext is built with an empty blob and anbt=2 stops at "built-in firmware rejected".
set -e
cd "$(dirname "$0")"
SDK=$(xcrun --sdk macosx --show-sdk-path); H=$SDK/System/Library/Frameworks/Kernel.framework/Headers
F="-arch x86_64 -mkernel -fno-builtin -nostdinc -I$H -DKERNEL -DKERNEL_PRIVATE -DAPPLE -DNeXT -mmacosx-version-min=12.0 -O2 -Wall"
X="-fapple-kext -std=gnu++17 -fno-rtti -fno-exceptions -Wno-unused-parameter -Wno-deprecated-declarations -Wno-inconsistent-missing-override"
python3 fw_blob.py "${M27_MT7925_BT_FW:--}" fw_blob.c
clang++ $F $X -c AnathemaBT.cpp -o AnathemaBT.o
clang $F -c fw_blob.c -o fw_blob.o
clang $F -c info.c -o info.o
clang $F -c kmod_glue.c -o kmod_glue.o
clang++ -arch x86_64 -mmacosx-version-min=12.0 -nostdlib -Xlinker -kext -Xlinker -export_dynamic AnathemaBT.o fw_blob.o info.o kmod_glue.o -o AnathemaBT
rm -rf AnathemaBT.kext && mkdir -p AnathemaBT.kext/Contents/MacOS
cp Info.plist AnathemaBT.kext/Contents/
cp AnathemaBT AnathemaBT.kext/Contents/MacOS/
rm -f AnathemaBT.o fw_blob.o info.o kmod_glue.o AnathemaBT fw_blob.c
