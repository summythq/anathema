#!/bin/bash
# Build the Zenbook S16 I/O kexts on Linux, with their firmware inside: speaker amps (AnathemaI2CHID), Bluetooth, USB-C,
# AMD microphone block and HDA. Each kext lands in its own source directory; do not commit or publish them.
#
# usage: build-io.sh
#   FW            where the firmware goes (default ${WORK:-~/m27}/fw/zenbook-s16), fetched by fetch_firmware.py
#   SDK, KEXTLD   as kext/portable/build.sh
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
kext=$here/../kext
FW=${FW:-${WORK:-$HOME/m27}/fw/zenbook-s16}
python3 -I "$here/fetch_firmware.py" "$FW" cirrus bluetooth
FW=$(cd "$FW" && pwd)
export M27_AMP_FW_DIR=$FW/cirrus M27_MT7925_BT_FW=$FW/mediatek/mt7925/BT_RAM_CODE_MT7925_1_1_hdr.bin
for k in AnathemaI2CHID AnathemaBT AnathemaUCSI AnathemaACP AnathemaHDA; do
	bash "$kext/portable/build.sh" "$kext/$k"
	sha256sum "$kext/$k/$k.kext/Contents/MacOS/$k"
done
