#!/bin/bash
# build-vulkan.sh: Vulkan for macOS guests, cross-built on Linux, one package with two drivers:
#   Venus (Mesa's virtio-gpu Vulkan driver, MIT) with our backend for AnathemaFB's user client: the host's GPU, in a
#     VM with virtio-gpu 3D (QEMU virtio-vga-gl,venus=on)
#   lavapipe (Mesa's CPU Vulkan driver on llvmpipe's JIT, MIT) with a static LLVM (Apache-2.0 WITH LLVM-exception):
#     any machine, no GPU needed; also the device the Metal layer runs on when there is no GPU
# plus window surfaces without Metal (VK_EXT_metal_surface, VK_MVK_macos_surface, swapchain: mesa/0002), the Khronos
# Vulkan loader and vulkaninfo (Apache-2.0), and our tests vktest, vktri, anvgpu-test (MIT). Sources are fetched at
# pinned versions and checked; nothing of theirs is committed.
#   usage: build-vulkan.sh                      into $OUT (default ${WORK:-~/m27}/vulkan)
#   DRIVERS="venus lavapipe"  which drivers (default both; lavapipe needs LLVM, built once into $OUT/llvm, ~7 min)
#   SDK=path   the macOS SDK (default ${WORK:-~/m27}/sdk/MacOSX.sdk; tools/m27/kext/fetch_kernel_headers.py)
#   FORCE_LLVM=1  build LLVM again even if $OUT/llvm is complete
#   needs: clang/lld/llvm-ar 17+ (lavapipe: llvm-tblgen and the host libLLVM 23.1.5, the LLVM version below: the
#     host tblgen generates the target's tables and the host libLLVM runs the target's llvm-config), meson >= 1.4,
#     ninja, cmake, python3 with mako and yaml, glslc, curl
#   output: $OUT/pkg (a tree to unpack at / in the guest) and $OUT/anathema-vulkan-macos-x86_64.tar.gz:
#     /Library/Anathema/Vulkan/lib/libvulkan_virtio.dylib (Venus), libvulkan_lvp.dylib (lavapipe), libvulkan.1.dylib
#     /Library/Anathema/Vulkan/bin/{vulkaninfo,vktest,vktri,anvgpu-test}
#     /Library/Anathema/Vulkan/LICENSES/ (Mesa, Khronos, LLVM)
#     /Library/Anathema/Vulkan/icd.d/anathema_{venus,lvp}_icd.x86_64.json
#     /usr/local/share/vulkan/icd.d/: both manifests; implicit_layer.d/: Mesa's device-select layer (a GPU before the CPU)
#     /usr/local/lib/libvulkan{,.1}.dylib (links)
#
# The lavapipe JIT on macOS: llvmpipe runs MCJIT with SectionMemoryManager, which maps code read-write and then
# mprotects it read-execute, without MAP_JIT. x86_64 macOS allows that in any process without the hardened runtime; a
# hardened client needs com.apple.security.cs.allow-unsigned-executable-memory (allow-jit alone does not cover pages
# that are not MAP_JIT). The LLVM steps and mesa/0003 come from the Metal layer's lavapipe build (tools/m27/metal).
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
repo=$(cd "$here/../../.." && pwd)
W=${WORK:-$HOME/m27}
SDK=${SDK:-$W/sdk/MacOSX.sdk}
OUT=${OUT:-$W/vulkan}
DRIVERS=${DRIVERS:-venus lavapipe}
want() { case " $DRIVERS " in *" $1 "*) return 0;; esac; return 1; }
JOBS=${JOBS:-8}
PREFIX=/Library/Anathema/Vulkan
MESA=26.3.1 VK=1.4.363 LLVM=23.1.5
log() { printf '[%s] %s\n' "$(date +%H:%M:%S)" "$*" >&2; }
die() { log "ERROR: $*"; exit 1; }
for t in clang clang++ llvm-ar llvm-ranlib llvm-install-name-tool meson ninja cmake python3 glslc curl sha256sum; do
	command -v $t >/dev/null || die "missing tool: $t"
done
[ -f "$SDK/usr/lib/libSystem.tbd" ] || die "no macOS SDK with libSystem.tbd at $SDK"
python3 -c 'import mako, yaml' 2>/dev/null || die "python3 needs mako and yaml (Mesa's generators)"
if want lavapipe; then
	for t in llvm-tblgen llvm-config; do command -v $t >/dev/null || die "missing tool: $t (lavapipe)"; done
	# the host's llvm-tblgen generates the target LLVM's tables, so building that LLVM needs the same version; once it
	# is built, the host's libLLVM only runs its llvm-config (linked by soname, libLLVM.so.MAJOR.MINOR)
	host=$(llvm-config --version)
	if [ -n "${FORCE_LLVM:-}" ] || [ ! -f "$OUT/llvm/.done" ]; then
		[ "$host" = "$LLVM" ] || die "lavapipe: host LLVM is $host, need $LLVM to build LLVM $LLVM"
	else
		[ "${host%.*}" = "${LLVM%.*}" ] || die "lavapipe: host LLVM is $host, need ${LLVM%.*}.x for the built LLVM's llvm-config"
	fi
fi
want venus || want lavapipe || die "DRIVERS names neither venus nor lavapipe"
mkdir -p "$OUT/dl" "$OUT/src" "$OUT/build"

fetch() { # name url sha256
	local f=$OUT/dl/$1
	if [ ! -f "$f" ] || [ "$(sha256sum <"$f" | cut -d' ' -f1)" != "$3" ]; then
		log "fetch $1"
		curl -fsSL -o "$f.part" "$2" && mv "$f.part" "$f"
	fi
	[ "$(sha256sum <"$f" | cut -d' ' -f1)" = "$3" ] || die "$1: sha256 mismatch"
}
fetch mesa-$MESA.tar.xz https://archive.mesa3d.org/mesa-$MESA.tar.xz \
	4e4e438eac7b840a9383988cbb7c08dad8041da544b9319fc26d319fa7348961
fetch Vulkan-Headers-$VK.tar.gz https://github.com/KhronosGroup/Vulkan-Headers/archive/refs/tags/v$VK.tar.gz \
	cbaf687d3c59b9666fe080e7f8396b6b4f4d344a768ee6b337c59852f4526b68
fetch Vulkan-Loader-$VK.tar.gz https://github.com/KhronosGroup/Vulkan-Loader/archive/refs/tags/v$VK.tar.gz \
	cc520304a4d8de9a6a1699553d6090aef0c25f87ef6cbc16b7c84ebd99093264
fetch Vulkan-Tools-$VK.tar.gz https://github.com/KhronosGroup/Vulkan-Tools/archive/refs/tags/v$VK.tar.gz \
	a41172b681c2b9d40e154b0e3acd56b10e12eb910c4dbe60a1d90db0b73e01b2
want lavapipe && fetch llvm-project-$LLVM.src.tar.xz \
	https://github.com/llvm/llvm-project/releases/download/llvmorg-$LLVM/llvm-project-$LLVM.src.tar.xz \
	fb50b1eac93ddeb3aa8dab4cfe324dff74f4a9c2bdee6160c9e36188f8d06a6e

log "sources"
S=$OUT/src B=$OUT/build
rm -rf "$S/mesa-$MESA" "$S/Vulkan-Headers-$VK" "$S/Vulkan-Loader-$VK" "$S/Vulkan-Tools-$VK"
for f in mesa-$MESA.tar.xz Vulkan-Headers-$VK.tar.gz Vulkan-Loader-$VK.tar.gz Vulkan-Tools-$VK.tar.gz; do tar -C "$S" -xf "$OUT/dl/$f"; done
for p in "$here"/mesa/*.patch; do patch -d "$S/mesa-$MESA" -p1 --forward -s <"$p" || die "patch $(basename "$p") does not apply"; done
cp "$here/mesa/vn_renderer_anathema.c" "$repo/tools/m27/kext/AnathemaFB/AnathemaVirtGPU.h" "$S/mesa-$MESA/src/virtio/vulkan/"
# vulkaninfo without the Metal surface (AppKit, QuartzCore): Venus here has no window system yet
sed -i 's/^if(APPLE)$/if(FALSE) # anathema: no Metal surface/; s/^elseif(APPLE)$/elseif(FALSE) # anathema/' \
	"$S/Vulkan-Tools-$VK/vulkaninfo/CMakeLists.txt"

T="-target x86_64-apple-macos13 -isysroot $SDK"
cat >"$B/darwin-x86_64.ini" <<INI
[binaries]
c = ['clang', '-target', 'x86_64-apple-macos13', '-isysroot', '$SDK']
cpp = ['clang++', '-target', 'x86_64-apple-macos13', '-isysroot', '$SDK']
objc = ['clang', '-target', 'x86_64-apple-macos13', '-isysroot', '$SDK']
c_ld = 'lld'
cpp_ld = 'lld'
objc_ld = 'lld'
ar = 'llvm-ar'
strip = 'llvm-strip'
pkg-config = 'false'
install_name_tool = 'llvm-install-name-tool'
[host_machine]
system = 'darwin'
subsystem = 'macos'
kernel = 'xnu'
cpu_family = 'x86_64'
cpu = 'x86_64'
endian = 'little'
INI
cat >"$B/darwin-x86_64.cmake" <<CM
set(CMAKE_SYSTEM_NAME Darwin)
set(CMAKE_SYSTEM_PROCESSOR x86_64)
set(CMAKE_OSX_SYSROOT $SDK)
set(CMAKE_OSX_ARCHITECTURES x86_64)
set(CMAKE_OSX_DEPLOYMENT_TARGET 13.0)
set(CMAKE_C_COMPILER clang)
set(CMAKE_CXX_COMPILER clang++)
set(CMAKE_ASM_COMPILER clang)
set(CMAKE_C_COMPILER_TARGET x86_64-apple-macos13)
set(CMAKE_CXX_COMPILER_TARGET x86_64-apple-macos13)
set(CMAKE_ASM_COMPILER_TARGET x86_64-apple-macos13)
set(CMAKE_EXE_LINKER_FLAGS_INIT "-fuse-ld=lld")
set(CMAKE_SHARED_LINKER_FLAGS_INIT "-fuse-ld=lld")
set(CMAKE_MODULE_LINKER_FLAGS_INIT "-fuse-ld=lld")
set(CMAKE_AR llvm-ar)
set(CMAKE_RANLIB llvm-ranlib)
set(CMAKE_INSTALL_NAME_TOOL llvm-install-name-tool)
set(CMAKE_FIND_ROOT_PATH $SDK $B/hdr $B/stage$PREFIX)
set(CMAKE_FIND_ROOT_PATH_MODE_PROGRAM NEVER)
set(CMAKE_FIND_ROOT_PATH_MODE_LIBRARY ONLY)
set(CMAKE_FIND_ROOT_PATH_MODE_INCLUDE ONLY)
set(CMAKE_FIND_ROOT_PATH_MODE_PACKAGE ONLY)
CM

# LLVM: the components Mesa's meson.build asks for with llvmpipe + lavapipe on darwin (llvm_modules: bitwriter engine
# mcdisassembler core executionengine scalaropts transformutils instcombine native all-targets mcjit, optional
# coroutines lto), plus what the Metal layer links (bitreader irreader analysis)
LLVM_COMPONENTS="bitwriter engine mcdisassembler core executionengine scalaropts transformutils instcombine native
	all-targets mcjit coroutines lto passes ipo bitreader irreader analysis support"
L=$OUT/llvm
if want lavapipe && { [ -n "${FORCE_LLVM:-}" ] || [ ! -f "$L/.done" ]; }; then
	log "LLVM $LLVM sources"
	rm -rf "$S/llvm-project-$LLVM.src" "$B/llvm" "$L"
	# only llvm/, its cmake helpers and libc/ (LLVM's Support uses libc's shared math headers): clang, mlir, lldb
	# etc. are most of the tarball
	tar -C "$S" -xf "$OUT/dl/llvm-project-$LLVM.src.tar.xz" llvm-project-$LLVM.src/llvm llvm-project-$LLVM.src/cmake \
		llvm-project-$LLVM.src/third-party llvm-project-$LLVM.src/libc
	log "LLVM configure"
	# the host's llvm-tblgen stands in for every tablegen (llvm-min-tblgen too), so no native tools are built;
	# LLVM_CONFIG_PATH keeps cmake from planning a native llvm-config build. No zlib/zstd/xml/ffi: nothing here
	# reads compressed sections, and each would be one more macOS library to link.
	cmake -S "$S/llvm-project-$LLVM.src/llvm" -B "$B/llvm" -G Ninja -DCMAKE_TOOLCHAIN_FILE="$B/darwin-x86_64.cmake" \
		-DCMAKE_BUILD_TYPE=Release -DCMAKE_INSTALL_PREFIX="$L" -DLLVM_ENABLE_ASSERTIONS=OFF \
		-DLLVM_TARGETS_TO_BUILD=X86 -DLLVM_HOST_TRIPLE=x86_64-apple-darwin22.0.0 \
		-DLLVM_DEFAULT_TARGET_TRIPLE=x86_64-apple-darwin22.0.0 \
		-DLLVM_TABLEGEN=/usr/bin/llvm-tblgen -DLLVM_NATIVE_TOOL_DIR=/usr/bin -DLLVM_CONFIG_PATH=/usr/bin/llvm-config \
		-DLLVM_ENABLE_RTTI=ON -DLLVM_ENABLE_EH=OFF -DLLVM_ENABLE_PROJECTS= -DLLVM_ENABLE_RUNTIMES= \
		-DLLVM_BUILD_TOOLS=OFF -DLLVM_BUILD_UTILS=OFF -DLLVM_INCLUDE_UTILS=OFF -DLLVM_INCLUDE_TESTS=OFF \
		-DLLVM_INCLUDE_EXAMPLES=OFF -DLLVM_INCLUDE_BENCHMARKS=OFF -DLLVM_INCLUDE_DOCS=OFF -DLLVM_BUILD_DOCS=OFF \
		-DLLVM_ENABLE_BINDINGS=OFF -DLLVM_ENABLE_OCAMLDOC=OFF -DLLVM_ENABLE_ZLIB=OFF -DLLVM_ENABLE_ZSTD=OFF \
		-DLLVM_ENABLE_LIBXML2=OFF -DLLVM_ENABLE_LIBEDIT=OFF -DLLVM_ENABLE_LIBPFM=OFF -DLLVM_ENABLE_FFI=OFF \
		-DLLVM_ENABLE_CURL=OFF -DLLVM_ENABLE_HTTPLIB=OFF -DLLVM_BUILD_LLVM_DYLIB=OFF -DLLVM_LINK_LLVM_DYLIB=OFF \
		-DBUILD_SHARED_LIBS=OFF >"$B/llvm-configure.log" 2>&1 || { tail -30 "$B/llvm-configure.log"; die "llvm configure failed"; }

	log "llvm-config (host program, answers for the macOS libs)"
	# llvm-config.cpp compiled against this tree's generated BuildVariables.inc and LibraryDependencies.inc, linked
	# to the host's libLLVM (same version). Placed in $L/bin it reports $L/include and $L/lib.
	mkdir -p "$L/bin"
	mkconfig() { # dir with the .inc files to use
		clang++ -std=c++17 -O1 -I"$1" -I"$B/llvm/tools/llvm-config" -I"$B/llvm/include" \
			-I"$S/llvm-project-$LLVM.src/llvm/include" "$S/llvm-project-$LLVM.src/llvm/tools/llvm-config/llvm-config.cpp" \
			-o "$L/bin/llvm-config" -L"$(llvm-config --libdir)" -l:libLLVM.so."${LLVM%.*}" \
			-Wl,-rpath,"$(llvm-config --libdir)"
	}
	mkconfig "$B/llvm/tools/llvm-config"
	# nothing is built yet, so llvm-config names every library the components need as "missing"
	targets=$("$L/bin/llvm-config" --libnames --link-static $LLVM_COMPONENTS 2>&1 \
		| sed -n 's|.*missing: .*/lib\(LLVM[^/]*\)\.a$|\1|p' || true)
	[ -n "$targets" ] || die "llvm-config cannot resolve the components"
	log "LLVM build: $(echo $targets | wc -w) libraries"
	nice -n 10 ninja -C "$B/llvm" -j"$JOBS" $targets llvm-headers >"$B/llvm-build.log" 2>&1 \
		|| { grep -E "error|FAILED" "$B/llvm-build.log" | head -20; die "llvm build failed"; }
	nice -n 10 ninja -C "$B/llvm" install-llvm-headers >>"$B/llvm-build.log" 2>&1 || die "llvm header install failed"
	mkdir -p "$L/lib"
	for t in $targets; do cp "$B/llvm/lib/lib$t.a" "$L/lib/"; done
	# rebuild llvm-config with the components we did not build marked not installed: meson asks --shared-mode and
	# --components for "all", which would otherwise fail on the missing archives or offer components we lack
	mkdir -p "$B/llvm-config-inst"
	awk -v lib="$L/lib" '/^ *\{ "[^"]*", "LLVM[^"]*", true,/ {
		split($0, f, "\""); if (system("test -f " lib "/lib" f[4] ".a")) sub(/, true,/, ", false,") } { print }' \
		"$B/llvm/tools/llvm-config/LibraryDependencies.inc" >"$B/llvm-config-inst/LibraryDependencies.inc"
	mkconfig "$B/llvm-config-inst"
	"$L/bin/llvm-config" --libfiles --link-static $LLVM_COMPONENTS >/dev/null || die "installed LLVM is incomplete"
	[ "$("$L/bin/llvm-config" --shared-mode)" = static ] || die "llvm-config does not see a complete static LLVM"
	touch "$L/.done"
fi

if want lavapipe; then
	# meson queries this llvm-config as the cross one
	sed -i "/^\[binaries\]/a llvm-config = '$L/bin/llvm-config'" "$B/darwin-x86_64.ini"
fi

log "Vulkan headers"
rm -rf "$B/hdr-build" "$B/hdr" "$B/stage"
cmake -S "$S/Vulkan-Headers-$VK" -B "$B/hdr-build" -DCMAKE_INSTALL_PREFIX="$B/hdr" >"$B/headers.log"
cmake --install "$B/hdr-build" >>"$B/headers.log"

VK_DRIVERS= MESA_TARGETS=
want venus && { VK_DRIVERS=virtio; MESA_TARGETS="src/virtio/vulkan/libvulkan_virtio.dylib src/virtio/vulkan/virtio_icd.x86_64.json"; }
LLVM_OPTS="-Dllvm=disabled"
if want lavapipe; then
	VK_DRIVERS=${VK_DRIVERS:+$VK_DRIVERS,}swrast
	MESA_TARGETS="$MESA_TARGETS src/gallium/targets/lavapipe/libvulkan_lvp.dylib src/gallium/targets/lavapipe/lvp_icd.x86_64.json"
	# static LLVM, so the dylib carries its own JIT
	LLVM_OPTS="-Dllvm=enabled -Dshared-llvm=disabled -Dcpp_rtti=true"
fi
log "Mesa $MESA: $DRIVERS"
rm -rf "$B/mesa"
(cd "$S/mesa-$MESA" && meson setup "$B/mesa" --cross-file "$B/darwin-x86_64.ini" --buildtype=release --prefix=$PREFIX \
	-Dvulkan-drivers=$VK_DRIVERS -Dgallium-drivers= -Dplatforms=macos -Dglx=disabled -Degl=disabled -Dgbm=disabled \
	-Dopengl=false -Dgles1=disabled -Dgles2=disabled $LLVM_OPTS -Dzstd=disabled -Dxmlconfig=disabled \
	-Dexpat=disabled -Dvalgrind=disabled -Dlibunwind=disabled -Dbuild-tests=false -Dvideo-codecs= \
	-Dspirv-tools=disabled -Dvulkan-layers=device-select -Dtools=) >"$B/mesa-setup.log" 2>&1 || { tail -20 "$B/mesa-setup.log"; die "mesa setup failed"; }
# Mesa's device-select layer: the loader lists drivers in no particular order on macOS (it sorts them on Linux
# only), so with both drivers the CPU could come first; the layer puts a GPU first (MESA_VK_DEVICE_SELECT works too)
MESA_TARGETS="$MESA_TARGETS src/vulkan/device-select-layer/libVkLayer_MESA_device_select.dylib"
nice ninja -C "$B/mesa" -j"$JOBS" $MESA_TARGETS \
	>"$B/mesa-build.log" 2>&1 || { grep -E "error|FAILED" "$B/mesa-build.log" | head -20; die "mesa build failed"; }

log "Vulkan loader $VK"
rm -rf "$B/loader"
cmake -S "$S/Vulkan-Loader-$VK" -B "$B/loader" -G Ninja -DCMAKE_TOOLCHAIN_FILE="$B/darwin-x86_64.cmake" \
	-DCMAKE_BUILD_TYPE=Release -DVULKAN_HEADERS_INSTALL_DIR="$B/hdr" -DCMAKE_PREFIX_PATH="$B/hdr" \
	-DCMAKE_INSTALL_PREFIX=$PREFIX -DBUILD_TESTS=OFF -DAPPLE_STATIC_LOADER=OFF >"$B/loader.log" 2>&1
nice ninja -C "$B/loader" -j"$JOBS" >>"$B/loader.log" 2>&1 || { tail -20 "$B/loader.log"; die "loader build failed"; }
DESTDIR="$B/stage" cmake --install "$B/loader" >>"$B/loader.log"

log "vulkaninfo"
rm -rf "$B/tools"
cmake -S "$S/Vulkan-Tools-$VK" -B "$B/tools" -G Ninja -DCMAKE_TOOLCHAIN_FILE="$B/darwin-x86_64.cmake" \
	-DCMAKE_BUILD_TYPE=Release -DBUILD_CUBE=OFF -DBUILD_ICD=OFF -DBUILD_TESTS=OFF -DCMAKE_INSTALL_PREFIX=$PREFIX \
	-DCMAKE_PREFIX_PATH="$B/hdr;$B/stage$PREFIX" >"$B/tools.log" 2>&1
nice ninja -C "$B/tools" -j"$JOBS" vulkaninfo >>"$B/tools.log" 2>&1 || { tail -20 "$B/tools.log"; die "vulkaninfo build failed"; }

log "vktest, vktri, anvgpu-test"
mkdir -p "$B/vktest"
for s in saxpy.comp flops.comp tri.vert tri.frag; do
	glslc -O --target-env=vulkan1.1 -mfmt=num "$here/vktest/$s" -o "$B/vktest/$(echo $s | tr . _).inc"
done
clang $T -fuse-ld=lld -O2 -I"$B/hdr/include" -I"$B/vktest" "$here/vktest/vktest.c" -L"$B/stage$PREFIX/lib" -lvulkan \
	-Wl,-rpath,$PREFIX/lib -o "$B/vktest/vktest"
mkdir -p "$B/vktri"
for s in tri.vert tri.frag cube.vert cube.frag; do
	glslc -O --target-env=vulkan1.1 -mfmt=num "$here/vktri/$s" -o "$B/vktri/$(echo $s | tr . _).inc"
done
clang $T -fuse-ld=lld -O2 -fobjc-arc -I"$B/hdr/include" -I"$B/vktri" "$here/vktri/vktri.m" -L"$B/stage$PREFIX/lib" -lvulkan \
	-Wl,-rpath,$PREFIX/lib -framework AppKit -framework QuartzCore -o "$B/vktri/vktri"
clang $T -fuse-ld=lld -O2 -Wall -I"$repo/tools/m27/kext/AnathemaFB" "$here/anvgpu-test.c" -framework IOKit -framework IOSurface \
	-framework CoreFoundation -o "$B/anvgpu-test"

log "package"
P=$OUT/pkg
rm -rf "$P"
mkdir -p "$P$PREFIX/lib" "$P$PREFIX/bin" "$P$PREFIX/icd.d" "$P/usr/local/share/vulkan/icd.d" "$P/usr/local/lib"
cp -a "$B/stage$PREFIX/lib/"libvulkan*.dylib "$P$PREFIX/lib/"
if want venus; then
	cp "$B/mesa/src/virtio/vulkan/libvulkan_virtio.dylib" "$P$PREFIX/lib/"
	cp "$B/mesa/src/virtio/vulkan/virtio_icd.x86_64.json" "$P$PREFIX/icd.d/anathema_venus_icd.x86_64.json"
	cp "$B/mesa/src/virtio/vulkan/virtio_icd.x86_64.json" "$P/usr/local/share/vulkan/icd.d/anathema_venus_icd.x86_64.json"
fi
mkdir -p "$P/usr/local/share/vulkan/implicit_layer.d"
cp "$B/mesa/src/vulkan/device-select-layer/libVkLayer_MESA_device_select.dylib" "$P$PREFIX/lib/"
sed "s|\"library_path\": *\"[^\"]*\"|\"library_path\": \"$PREFIX/lib/libVkLayer_MESA_device_select.dylib\"|" \
	"$S/mesa-$MESA/src/vulkan/device-select-layer/VkLayer_MESA_device_select.json.in" \
	>"$P/usr/local/share/vulkan/implicit_layer.d/VkLayer_MESA_device_select.json"
grep -q "$PREFIX/lib/libVkLayer_MESA_device_select.dylib" "$P/usr/local/share/vulkan/implicit_layer.d/VkLayer_MESA_device_select.json" \
	|| die "device-select manifest: library_path not set"
if want lavapipe; then
	cp "$B/mesa/src/gallium/targets/lavapipe/libvulkan_lvp.dylib" "$P$PREFIX/lib/"
	cp "$B/mesa/src/gallium/targets/lavapipe/lvp_icd.x86_64.json" "$P$PREFIX/icd.d/anathema_lvp_icd.x86_64.json"
	cp "$B/mesa/src/gallium/targets/lavapipe/lvp_icd.x86_64.json" "$P/usr/local/share/vulkan/icd.d/anathema_lvp_icd.x86_64.json"
fi
ln -s $PREFIX/lib/libvulkan.1.dylib "$P/usr/local/lib/libvulkan.1.dylib"
ln -s $PREFIX/lib/libvulkan.1.dylib "$P/usr/local/lib/libvulkan.dylib"
cp "$B/tools/vulkaninfo/vulkaninfo" "$B/vktest/vktest" "$B/vktri/vktri" "$B/anvgpu-test" "$P$PREFIX/bin/"
# the licences of what is in the package (THIRD_PARTY.md): Mesa (its summary and its licence texts), the Khronos
# loader, tools and headers, and LLVM where lavapipe links it
L=$P$PREFIX/LICENSES
mkdir -p "$L"
cp "$S/mesa-$MESA/docs/license.rst" "$L/mesa-license.rst"
cp -R "$S/mesa-$MESA/licenses" "$L/mesa-licenses"
cp "$S/Vulkan-Loader-$VK/LICENSE.txt" "$L/Vulkan-Loader-LICENSE.txt"
cp "$S/Vulkan-Tools-$VK/LICENSE.txt" "$L/Vulkan-Tools-LICENSE.txt"
cp "$S/Vulkan-Headers-$VK/LICENSE.md" "$L/Vulkan-Headers-LICENSE.md"
if want lavapipe; then
	tar -xOJf "$OUT/dl/llvm-project-$LLVM.src.tar.xz" "llvm-project-$LLVM.src/llvm/LICENSE.TXT" >"$L/LLVM-LICENSE.TXT"
	cp "$L/LLVM-LICENSE.TXT" "$OUT/llvm/LICENSE.TXT"   # for builds that link this LLVM too (tools/m27/metal)
fi
# owners and modes as installed: root:wheel, 755 directories and programs, 644 data (unpacked as root, tar keeps them)
tar -C "$P" --owner=0 --group=0 --numeric-owner -czf "$OUT/anathema-vulkan-macos-x86_64.tar.gz" .
log "done: $OUT/anathema-vulkan-macos-x86_64.tar.gz (unpack at / in the guest as root)"
find "$P" -type f -o -type l | sed "s|^$P||" | sort
