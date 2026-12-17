#!/bin/bash
# build.sh: build the app and write fix-usb.img (fix.sh padded to 1 MiB + pay.tar padded to a MiB multiple).
# Output: fix-usb.img, pay.tar, pay/ staging next to this script (or under $1).
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
usb=$(cd "$here/.." && pwd)
out=${1:-$here/out}
mkdir -p "$out"
# x86_64: nothing here translates the app, so it has to run as it is
ARCHS=x86_64 bash "$usb/app/build.sh" "$out" >/dev/null
stage=$out/pay
rm -rf "$stage"; mkdir -p "$stage"
cp "$here/pay/apply.sh" "$usb/agent/install-to-disk.sh" "$usb/agent/m27-installer-agent.sh" "$usb/agent/m27.installer.plist" "$stage/"
cp -R "$out/M27Installer.app" "$stage/M27Installer.app"
COPYFILE_DISABLE=1 tar -C "$stage" -cf "$out/pay.tar" .
python3 -I - "$here/fix.sh" "$out/pay.tar" "$out/fix-usb.img" <<'PY'
import sys
M = 1 << 20
f = open(sys.argv[1], 'rb').read(); p = open(sys.argv[2], 'rb').read()
assert len(f) <= M
open(sys.argv[3], 'wb').write(f + b'\0' * (M - len(f)) + p + b'\0' * ((-len(p)) % M))
PY
echo "fix-usb.img: $(wc -c <"$out/fix-usb.img") bytes"
tar -tvf "$out/pay.tar"
