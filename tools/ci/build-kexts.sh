#!/bin/bash
# Compiles and links every kext that builds on a Mac, against the SDK's own headers. Nothing from Apple is in git.
# A compile check only: nothing is loaded, and the Wi-Fi kexts get dummy files in place of the makers' firmware,
# so what comes out of this must never be installed.
#   tools/ci/build-kexts.sh        (on a Mac with the Command Line Tools or Xcode; fetches pinned third party sources)
set -euo pipefail
K=$(cd "$(dirname "$0")/../m27/kext" && pwd)
T=$(mktemp -d); trap 'rm -rf "$T"' EXIT

mkdir -p "$T/mt76" "$T/qwx/WCN6855/hw2.0" "$T/qwx/QCA6390/hw2.0"
echo dummy >"$T/iwlwifi-cc-a0-77.ucode"
for n in WIFI_MT7961_patch_mcu_1_2_hdr WIFI_RAM_CODE_MT7961_1 WIFI_MT7922_patch_mcu_1_1_hdr WIFI_RAM_CODE_MT7922_1; do
	echo dummy >"$T/mt76/$n.bin"
done
for c in WCN6855 QCA6390; do for f in amss m3 board-2 regdb; do echo dummy >"$T/qwx/$c/hw2.0/$f.bin"; done; done
export IWL_FW="$T/iwlwifi-cc-a0-77.ucode" MT76_FW_DIR="$T/mt76" QWX_FW_DIR="$T/qwx"

failed=
build() {
	local name=$1; shift
	echo "::group::$name"
	if "$@"; then echo "::endgroup::"; else echo "::endgroup::"; echo "::error::$name did not build"; failed="$failed $name"; fi
}
for script in "$K"/*/build.sh; do
	dir=$(basename "$(dirname "$script")")
	case $dir in
	portable | NVClean | AnathemaMetalNub) ;;   # not a kext, or built on Linux (.github/workflows/kext-nvclean.yml)
	thirdparty-net) build "$dir" bash "$script" "$T/thirdparty-net" ;;
	*) build "$dir" bash "$script" ;;
	esac
done
NO_INTEL=1 build "AnxWiFi80211 without Intel" bash "$K/AnxWiFi80211/build.sh"
[ -z "$failed" ] || { echo "failed:$failed" >&2; exit 1; }
echo "all kexts built"
