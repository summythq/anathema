#!/bin/bash
# Build AnathemaRadeon.kext for the Zenbook S16 (Radeon 880M, 1002:150E) with its 12 firmware files inside.
# The kext then holds AMD's binaries: do not commit or publish it.
#
# usage: build-radeon.sh OUT
#   DRMKMOD, FBSD_SYS, XNU, IOKIT_HEADERS   source trees, as kext/AnathemaRadeon/README.md
#   KEXTLD                                  anathema-kextld (default: the repo's release build)
#   FIRMWARE                                a directory with amdgpu/*.bin (default: OUT/fw, fetched and checked)
set -euo pipefail
[ $# = 1 ] || { sed -n '5,8p' "$0" >&2; exit 1; }
: "${DRMKMOD:?}" "${FBSD_SYS:?}" "${XNU:?}" "${IOKIT_HEADERS:?}"
radeon=$(cd "$(dirname "$0")/../kext/AnathemaRadeon" && pwd)
mkdir -p "$1"; out=$(cd "$1" && pwd)
if [ -z "${FIRMWARE:-}" ]; then
	FIRMWARE=$out/fw
	python3 -I "$radeon/fetch_firmware.py" "$FIRMWARE" strix
fi
export FIRMWARE RADEON_CHIPS=strix REQUIRE_FIRMWARE=1
python3 -I "$radeon/build.py" "$out"
[ "$(grep -vc '^#' "$out/firmware.txt")" = 12 ] || { echo "expected 12 firmware files, see $out/firmware.txt" >&2; exit 1; }
sha256sum "$out/AnathemaRadeon.kext/Contents/MacOS/AnathemaRadeon"
