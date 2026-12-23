#!/bin/bash
# Build AnxWiFi80211.kext for the Zenbook S16 (MT7925, 14c3:7925) with its firmware inside; do not commit or publish it.
#
# usage: build-wifi.sh
#   FW            where the firmware goes (default ${WORK:-~/m27}/fw), fetched from linux-firmware and checked by SHA-256
#   SDK, KEXTLD   as kext/portable/build.sh
# The Intel backend is in the same kext and wants its files too, so both sets are fetched.
set -euo pipefail
m27=$(cd "$(dirname "$0")/.." && pwd)
FW=${FW:-${WORK:-$HOME/m27}/fw}
python3 -I "$m27/drivers/wifi/fetch_firmware.py" "$FW"
python3 -I "$m27/drivers/wifi/fetch_firmware_mt76.py" "$FW/mt76"
FW=$(cd "$FW" && pwd)
export IWL_FW_DIR=$FW MT76_FW_DIR=$FW/mt76
bash "$m27/kext/portable/build.sh" "$m27/kext/AnxWiFi80211"
sha256sum "$m27/kext/AnxWiFi80211/AnxWiFi80211.kext/Contents/MacOS/AnxWiFi80211"
