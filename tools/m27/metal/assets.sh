#!/bin/bash
# assets.sh: the Metal layer for an installer's assets folder, built on Linux. anathema-core build puts both parts into
# every system it makes (crates/anathema-core/src/payload.rs GPU_VULKAN, GPU_METAL); the GUI installer image takes them
# with tools/m27/gui/image/build.sh --metal DIR.
#   DIR/anathema-vulkan-macos-x86_64.tar.gz   tools/m27/virtio3d/build-vulkan.sh: Venus, lavapipe, the Khronos loader
#                                             (/Library/Anathema/Vulkan, manifests in /usr/local/share/vulkan)
#   DIR/AnathemaMetal.bundle                  build-macos.sh, linking the LLVM build-vulkan.sh built
# Both carry their licence texts (THIRD_PARTY.md); this checks that they do.
#   usage: assets.sh DIR    (WORK, SDK, JOBS as build-vulkan.sh; VK_OUT default $WORK/vulkan, METAL_OUT $WORK/metal)
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
dir=${1:?usage: assets.sh DIR}
mkdir -p "$dir"
dir=$(realpath "$dir")
W=${WORK:-$HOME/m27}
VK_OUT=${VK_OUT:-$W/vulkan}
METAL_OUT=${METAL_OUT:-$W/metal}
OUT=$VK_OUT bash "$here/../virtio3d/build-vulkan.sh"
OUT=$METAL_OUT VULKAN_HEADERS=$VK_OUT/build/hdr/include LLVM_MACOS=$VK_OUT/llvm bash "$here/build-macos.sh"
pkg=$VK_OUT/anathema-vulkan-macos-x86_64.tar.gz
bundle=$METAL_OUT/AnathemaMetal.bundle
# what the system needs from the package: the drivers, the loader and the manifests where the loader looks
list=$(tar -tzf "$pkg")
for f in Library/Anathema/Vulkan/lib/libvulkan_virtio.dylib Library/Anathema/Vulkan/lib/libvulkan_lvp.dylib \
	Library/Anathema/Vulkan/lib/libvulkan.1.dylib usr/local/share/vulkan/icd.d/anathema_venus_icd.x86_64.json \
	usr/local/share/vulkan/icd.d/anathema_lvp_icd.x86_64.json Library/Anathema/Vulkan/LICENSES/mesa-license.rst \
	Library/Anathema/Vulkan/LICENSES/Vulkan-Loader-LICENSE.txt Library/Anathema/Vulkan/LICENSES/LLVM-LICENSE.TXT; do
	grep -qx "\./$f" <<<"$list" || { echo "assets.sh: $pkg has no $f" >&2; exit 1; }
done
for f in Contents/Info.plist Contents/Frameworks/libanametal.dylib Contents/Resources/LICENSES/LLVM-LICENSE.TXT \
	Contents/Resources/LICENSES/SPIRV-Headers-LICENSE; do
	[ -s "$bundle/$f" ] || { echo "assets.sh: $bundle has no $f" >&2; exit 1; }
done
rm -rf "$dir/AnathemaMetal.bundle"
cp -R "$bundle" "$pkg" "$dir/"
du -sh "$dir/AnathemaMetal.bundle" "$dir/anathema-vulkan-macos-x86_64.tar.gz"
