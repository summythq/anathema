#!/bin/bash
# build-anv.sh DIR: Mesa's Intel Vulkan driver (ANV) for x86_64 macOS on top of AnathemaXe, cross-built on Linux. Experimental.
# Everything it fetches and makes stays in DIR; the result is DIR/build/src/intel/vulkan/libvulkan_intel.dylib (not signed).
#   SDK=path    the macOS SDK (default ${WORK:-~/m27}/sdk/MacOSX.sdk; tools/m27/kext/fetch_kernel_headers.py)
#   MESA_URL    where Mesa's commit comes from (a commit names its content, so any mirror or local clone will do)
#   needs: git clang lld llvm-ar llvm-strip llvm-install-name-tool meson ninja python3 (mako, yaml, packaging) bison flex
#   glslangValidator, and for Mesa's shader compiler on the host: libclc, SPIRV-Tools and the SPIRV-LLVM translator of that clang
# Not part of build-vulkan.sh: that one builds a Mesa release, this patch is for the development commit below.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
[ $# = 1 ] || { sed -n '2,3p' "$0"; exit 2; }
SDK=${SDK:-${WORK:-$HOME/m27}/sdk/MacOSX.sdk}
MESA=103bc1356299e752dadf467029ee105ec2b62ab7
MESA_URL=${MESA_URL:-https://gitlab.freedesktop.org/mesa/mesa.git}
die() { echo "build-anv.sh: $*" >&2; exit 1; }
[ -f "$SDK/usr/lib/libSystem.tbd" ] || die "no macOS SDK with libSystem.tbd at $SDK"
for t in git clang ld64.lld llvm-ar llvm-strip llvm-install-name-tool meson ninja python3 bison flex glslangValidator; do
	command -v $t >/dev/null || die "missing tool: $t"
done
mkdir -p "$1"; W=$(cd "$1" && pwd)

[ -e "$W/mesa.ok" ] || {
	rm -rf "$W/mesa"; git init -q "$W/mesa"
	git -C "$W/mesa" fetch -q --depth 1 "$MESA_URL" $MESA
	git -C "$W/mesa" -c advice.detachedHead=false checkout -q FETCH_HEAD
	[ "$(git -C "$W/mesa" rev-parse HEAD)" = $MESA ] || die "not the Mesa commit asked for"
	git -C "$W/mesa" apply "$here/0001-anv-over-anathemaxe-for-macos.patch"
	touch "$W/mesa.ok"
}
common="-Dgallium-drivers= -Dplatforms= -Dglx=disabled -Degl=disabled -Dgbm=disabled -Dopengl=false -Dgles1=disabled
	-Dgles2=disabled -Dzstd=disabled -Dxmlconfig=disabled -Dexpat=disabled -Dvalgrind=disabled -Dlibunwind=disabled
	-Dbuild-tests=false -Dvideo-codecs= -Dtools= -Dvulkan-layers="
# Mesa compiles some of ANV's own shaders with two programs that run here, on the host
[ -e "$W/host.ok" ] || {
	rm -rf "$W/host"
	meson setup "$W/host" "$W/mesa" $common -Dvulkan-drivers= -Dllvm=enabled -Dmesa-clc=enabled -Dinstall-mesa-clc=true \
		-Dprecomp-compiler=enabled -Dinstall-precomp-compiler=true -Dbuildtype=release >"$W/host.log"
	ninja -C "$W/host" src/compiler/clc/mesa_clc src/compiler/spirv/vtn_bindgen2 >>"$W/host.log"
	touch "$W/host.ok"
}
export PATH=$W/host/src/compiler/clc:$W/host/src/compiler/spirv:$PATH
cat >"$W/cross.ini" <<INI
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
rm -rf "$W/build"
meson setup "$W/build" "$W/mesa" --cross-file "$W/cross.ini" $common -Dvulkan-drivers=intel -Dllvm=disabled \
	-Dmesa-clc=system -Dprecomp-compiler=system -Dspirv-tools=disabled -Dintel-rt=disabled -Dintel-elk=false \
	-Dprefix=/Library/Anathema/Vulkan -Dbuildtype=debugoptimized -Db_ndebug=true >"$W/build.log"
ninja -C "$W/build" ${JOBS:+-j "$JOBS"} src/intel/vulkan/libvulkan_intel.dylib >>"$W/build.log"
ls -l "$W/build/src/intel/vulkan/libvulkan_intel.dylib"
