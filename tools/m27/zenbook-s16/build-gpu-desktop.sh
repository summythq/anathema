#!/bin/bash
# Build the framebuffer and accelerator kexts of the Zenbook S16's GPU desktop on Linux. No firmware is needed.
# usage: build-gpu-desktop.sh        SDK, KEXTLD as kext/portable/build.sh; each kext lands in its own source directory
set -euo pipefail
kext=$(cd "$(dirname "$0")/../kext" && pwd)
for k in AnathemaFB AnathemaAccel; do
	bash "$kext/portable/build.sh" "$kext/$k"
	sha256sum "$kext/$k/$k.kext/Contents/MacOS/$k"
done
