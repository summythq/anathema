#!/bin/bash
# build-macos.sh: the Metal layer for x86_64 macOS, cross-built on Linux with LLVM clang and ld64.lld.
#   out/AnathemaMetal.bundle (the gate) with Contents/Frameworks/libanametal.dylib (translator + LLVM's bitcode reader
#   and the passes it uses, statically, + the Vulkan runtime; Vulkan itself is loaded at run time),
#   out/mtltest (the test runner), out/airgen (fixture generator), out/vkrun (the native Vulkan baseline)
# Inputs (environment):
#   SDK            macOS SDK (default ~/m27/sdk/MacOSX.sdk, the full one: tools/m27 fetches it)
#   LLVM_MACOS     static LLVM 23 for x86_64-apple-macos: the llvm/ folder tools/m27/virtio3d/build-vulkan.sh makes
#                  (it has the components below)
#   SPIRV_HEADERS  SPIRV-Headers include dir (default: SPIRV-Headers vulkan-sdk-1.4.335.0, fetched into $OUT/dl and checked
#                  against its SHA-256; MIT)
#   VULKAN_HEADERS Vulkan-Headers include dir (build-vulkan.sh's: <its OUT>/build/hdr/include)
#   LLVM_LICENSE   LLVM's LICENSE.TXT, shipped in the bundle (default $LLVM_MACOS/LICENSE.TXT, which build-vulkan.sh puts there)
#   OUT            output folder (default ./out-macos); ONLY=compile stops after compiling (no LLVM needed)
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
SDK=${SDK:-$HOME/m27/sdk/MacOSX.sdk}
OUT=${OUT:-$here/out-macos}
: "${VULKAN_HEADERS:?}"
if [ -z "${SPIRV_HEADERS:-}" ]; then
	SPV=vulkan-sdk-1.4.335.0 SPV_SHA=1c47ca6342ebe86f57b46b8dbeb266fa655a1ca8e10d07e45370ff2d9c36312e
	f=$OUT/dl/SPIRV-Headers-$SPV.tar.gz
	mkdir -p "$OUT/dl"
	if [ ! -f "$f" ] || [ "$(sha256sum <"$f" | cut -d' ' -f1)" != "$SPV_SHA" ]; then
		curl -fsSL -o "$f.part" "https://github.com/KhronosGroup/SPIRV-Headers/archive/refs/tags/$SPV.tar.gz" && mv "$f.part" "$f"
	fi
	[ "$(sha256sum <"$f" | cut -d' ' -f1)" = "$SPV_SHA" ] || { echo "SPIRV-Headers $SPV: sha256 mismatch" >&2; exit 1; }
	rm -rf "$OUT/SPIRV-Headers-$SPV" && tar -C "$OUT" -xzf "$f"
	SPIRV_HEADERS=$OUT/SPIRV-Headers-$SPV/include
	SPIRV_LICENSE=$OUT/SPIRV-Headers-$SPV/LICENSE
fi
mkdir -p "$OUT/obj"
T="-target x86_64-apple-macos15 -isysroot $SDK"
CXXF="$T -O2 -g0 -std=c++17 -fexceptions -fvisibility=hidden -Wall -Wno-unused-variable -Wno-unused-function -Wno-protocol \
 -Wno-objc-protocol-property-synthesis -Wno-deprecated-declarations -I$SPIRV_HEADERS -I$VULKAN_HEADERS -I$OUT"
glslc --target-env=vulkan1.3 -O -mfmt=num "$here/runtime/fillbytes.comp" -o "$OUT/fill.num"
{ echo "static const uint32_t kFillBytes[] = {"; cat "$OUT/fill.num"; echo "};"; } >"$OUT/fillbytes.inc"
LLVMF=""
if [ -z "${ONLY:-}" ]; then
	: "${LLVM_MACOS:?LLVM_MACOS=<llvm prefix for macos>}"
	LLVMF=$("$LLVM_MACOS/bin/llvm-config" --cxxflags | sed 's/-fno-exceptions//; s/-std=c++[0-9]*//')
else
	LLVMF="-I${LLVM_INC:?LLVM_INC=<a folder with only llvm/ and llvm-c/ headers>}" # compile check only
fi
objs=()
for s in spvbuilder translate passes cfg insts intrinsics air_intrinsics simd graphics textures; do
	clang++ $CXXF $LLVMF -c "$here/air2spv/$s.cpp" -o "$OUT/obj/$s.o" &
	objs+=("$OUT/obj/$s.o")
	[ "$(jobs -r | wc -l)" -ge "${JOBS:-8}" ] && wait -n
done
for s in calltimes twin vk object device buffer pipeline queue sync reflection formats texture render; do
	clang++ -x objective-c++ -fobjc-arc $CXXF -c "$here/runtime/$s.mm" -o "$OUT/obj/$s.o" &
	objs+=("$OUT/obj/$s.o")
	[ "$(jobs -r | wc -l)" -ge "${JOBS:-8}" ] && wait -n
done
clang $T -O2 -fobjc-arc -Wall -I$VULKAN_HEADERS -c "$here/runtime/gate.m" -o "$OUT/obj/gate.o"
wait
[ -n "${ONLY:-}" ] && { echo "compiled"; exit 0; }
LD="ld64.lld -arch x86_64 -platform_version macos 15.0 27.2 -syslibroot $SDK -adhoc_codesign -dead_strip"
B=$OUT/AnathemaMetal.bundle/Contents
rm -rf "$OUT/AnathemaMetal.bundle" && mkdir -p "$B/MacOS" "$B/Frameworks"
cp "$here/runtime/Info.plist" "$B/"
# what the bundle carries of others (THIRD_PARTY.md): LLVM is linked into libanametal.dylib, SPIRV-Headers compiled in
mkdir -p "$B/Resources/LICENSES"
LLVM_LICENSE=${LLVM_LICENSE:-$LLVM_MACOS/LICENSE.TXT}
[ -f "$LLVM_LICENSE" ] || { echo "no LLVM licence at $LLVM_LICENSE (LLVM_LICENSE=..., or a build-vulkan.sh LLVM)" >&2; exit 1; }
cp "$LLVM_LICENSE" "$B/Resources/LICENSES/LLVM-LICENSE.TXT"
SPIRV_LICENSE=${SPIRV_LICENSE:-$SPIRV_HEADERS/../LICENSE}
[ -f "$SPIRV_LICENSE" ] || { echo "no SPIRV-Headers licence at $SPIRV_LICENSE (SPIRV_LICENSE=...)" >&2; exit 1; }
cp "$SPIRV_LICENSE" "$B/Resources/LICENSES/SPIRV-Headers-LICENSE"
$LD -bundle -o "$B/MacOS/AnathemaMetal" "$OUT/obj/gate.o" -framework Foundation -framework Metal -framework IOKit -lobjc -lSystem
LLVMLIBS=$("$LLVM_MACOS/bin/llvm-config" --link-static --libs bitreader core linker passes transformutils scalaropts ipo analysis support)
LLVMSYS=$("$LLVM_MACOS/bin/llvm-config" --link-static --system-libs | sed 's/-lz//; s/-lzstd//; s/-lxml2//')
: >"$OUT/exports.txt" # nothing exported: the ObjC classes register through their metadata; LLVM stays private
$LD -dylib -install_name @rpath/libanametal.dylib -exported_symbols_list "$OUT/exports.txt" -o "$B/Frameworks/libanametal.dylib" "${objs[@]}" \
	-L"$("$LLVM_MACOS/bin/llvm-config" --libdir)" $LLVMLIBS $LLVMSYS \
	-framework Foundation -framework Metal -framework IOKit -framework IOSurface -lobjc -lc++ -lSystem
# the test programs: mtltest (Metal API), airgen (fixtures), vkrun (native Vulkan baseline, against the loader)
for p in mtltest; do
	clang $T -O2 -fobjc-arc -c "$here/harness/$p.m" -o "$OUT/obj/$p.o"
	$LD -execute -o "$OUT/$p" "$OUT/obj/$p.o" -framework Foundation -framework Metal -lobjc -lSystem
done
clang $T -O2 -fobjc-arc -Wall -c "$here/harness/rttest.m" -o "$OUT/obj/rttest.o"
$LD -execute -o "$OUT/rttest" "$OUT/obj/rttest.o" -framework Foundation -framework Metal -framework QuartzCore -lobjc -lSystem
clang $T -O2 -fobjc-arc -Wall -c "$here/harness/r2test.m" -o "$OUT/obj/r2test.o"
$LD -execute -o "$OUT/r2test" "$OUT/obj/r2test.o" -framework Foundation -framework Metal -framework MetalPerformanceShaders -framework QuartzCore -framework IOSurface -lobjc -lSystem
clang $T -O2 -fobjc-arc -Wall -c "$here/harness/mtlwin.m" -o "$OUT/obj/mtlwin.o"
$LD -execute -o "$OUT/mtlwin" "$OUT/obj/mtlwin.o" -framework Foundation -framework AppKit -framework Metal -framework QuartzCore -framework IOSurface -framework CoreGraphics -lobjc -lSystem
clang $T -O2 -fobjc-arc -Wall -c "$here/harness/mtldevs.m" -o "$OUT/obj/mtldevs.o"
$LD -execute -o "$OUT/mtldevs" "$OUT/obj/mtldevs.o" -framework Foundation -framework Metal -lobjc -lSystem
clang $T -O2 -fobjc-arc -Wall -c "$here/harness/sevtest.m" -o "$OUT/obj/sevtest.o"
$LD -execute -o "$OUT/sevtest" "$OUT/obj/sevtest.o" -framework Foundation -framework Metal -framework QuartzCore -lobjc -lSystem
clang $T -O2 -fobjc-arc -Wall -c "$here/harness/hangtest.m" -o "$OUT/obj/hangtest.o"
$LD -execute -o "$OUT/hangtest" "$OUT/obj/hangtest.o" -framework Foundation -framework Metal -framework QuartzCore -lobjc -lSystem
clang $T -O2 -fobjc-arc -c "$here/fixtures/airgen.m" -o "$OUT/obj/airgen.o"
$LD -execute -o "$OUT/airgen" "$OUT/obj/airgen.o" -framework Foundation -framework Metal -lobjc -lSystem
if [ -n "${VULKAN_LOADER_DIR:-}" ]; then
	clang $T -O2 -I"$VULKAN_HEADERS" -c "$here/harness/vkrun.c" -o "$OUT/obj/vkrun.o"
	$LD -execute -o "$OUT/vkrun" "$OUT/obj/vkrun.o" -L"$VULKAN_LOADER_DIR" -lvulkan -rpath /Library/Anathema/Vulkan/lib -lSystem
	clang $T -O2 -I"$VULKAN_HEADERS" -c "$here/harness/vkdraw.c" -o "$OUT/obj/vkdraw.o"
	$LD -execute -o "$OUT/vkdraw" "$OUT/obj/vkdraw.o" -L"$VULKAN_LOADER_DIR" -lvulkan -rpath /Library/Anathema/Vulkan/lib -lSystem
	clang $T -O2 -I"$VULKAN_HEADERS" -c "$here/harness/extprobe.c" -o "$OUT/obj/extprobe.o"
	$LD -execute -o "$OUT/extprobe" "$OUT/obj/extprobe.o" -L"$VULKAN_LOADER_DIR" -lvulkan -rpath /Library/Anathema/Vulkan/lib -lSystem
fi
echo "built $OUT/AnathemaMetal.bundle ($(du -sh "$B/Frameworks/libanametal.dylib" | cut -f1) runtime)"
