#!/bin/bash
# Build the Zenbook S16 power, battery and hotkey kexts on Linux. No firmware is needed.
# usage: build-power.sh        SDK, KEXTLD as kext/portable/build.sh; each kext lands in its own source directory
set -euo pipefail
kext=$(cd "$(dirname "$0")/../kext" && pwd)
for k in AnathemaPlatform AnathemaACPIPlatform; do
	bash "$kext/portable/build.sh" "$kext/$k"
	sha256sum "$kext/$k/$k.kext/Contents/MacOS/$k"
done
