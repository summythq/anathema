#!/usr/bin/env bash
# Builds the drivers release folder (tag drivers-vX.Y.Z) from this repository: the kexts listed in drivers.json,
# packed and signed by drivers-update.sh. Nothing is uploaded.
#
#   drivers-release.sh [--kexts DIR] [--notes FILE] <version> <out-dir> <key.pem>
#
# --kexts DIR takes prebuilt Anathema*.kext from DIR. Without it they are built here: with Xcode's tools on a Mac, or
# with tools/m27/kext/portable on Linux (see there). A copy is built, so the source folders stay clean. AnathemaRGE's
# build downloads Realtek's microcode (fetch_firmware.py); its licence goes into that kext.
# A kext's "match" comes from the ids in its Info.plist unless drivers.json gives one.
set -euo pipefail

die() { echo "drivers-release.sh: $*" >&2; exit 1; }
here=$(cd "$(dirname "$0")" && pwd)
src=$here/../m27/kext

kexts=""
pass=()
args=()
while [ $# -gt 0 ]; do
    case "$1" in
        --kexts) [ $# -ge 2 ] || die "--kexts needs a folder"; kexts=$2; shift 2 ;;
        --notes) [ $# -ge 2 ] || die "--notes needs a file"; pass+=(--notes "$2"); shift 2 ;;
        --*) die "unknown option $1" ;;
        *) args+=("$1"); shift ;;
    esac
done
[ ${#args[@]} -eq 3 ] || die "usage: drivers-release.sh [--kexts DIR] [--notes FILE] <version> <out-dir> <key.pem>"
[ -f "${args[2]}" ] || die "no key file ${args[2]}"

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
mkdir "$tmp/kexts"
names=$(python3 -I -c 'import json, sys; print("\n".join(e["kext"] for e in json.load(open(sys.argv[1]))))' "$here/drivers.json")

if [ -n "$kexts" ]; then
    for k in $names; do
        [ -d "$kexts/$k.kext" ] || die "no $kexts/$k.kext"
        cp -R "$kexts/$k.kext" "$tmp/kexts/"
    done
else
    cp -R "$src" "$tmp/src"
    for k in $names; do
        echo "building $k" >&2
        bash "$tmp/src/$k/build.sh" > "$tmp/$k.log" 2>&1 || { tail -20 "$tmp/$k.log" >&2; die "$k did not build"; }
        cp -R "$tmp/src/$k/$k.kext" "$tmp/kexts/"
    done
    mkdir -p "$tmp/kexts/AnathemaRGE.kext/Contents/Resources"
    cp "$tmp/src/AnathemaRGE/rge-license" "$tmp/kexts/AnathemaRGE.kext/Contents/Resources/"
fi

python3 -I - "$here/drivers.json" "$tmp/kexts" > "$tmp/kexts/spec.json" <<'PY'
import json, os, plistlib, sys
listing, kexts = sys.argv[1:]

def matches(plist):
    """The PCI and USB ids the kext's personalities name."""
    pci, usb = set(), set()
    for p in plist.get("IOKitPersonalities", {}).values():
        for key in ("IOPCIMatch", "IOPCIPrimaryMatch"):
            for word in str(p.get(key, "")).split():
                value, _, mask = word.partition("&")
                if mask:
                    sys.exit("drivers-release.sh: a masked PCI match needs a \"match\" in drivers.json: " + word)
                n = int(value, 16)
                pci.add(("%04x" % (n & 0xffff), "%04x" % (n >> 16)))
        if "idVendor" in p and "idProduct" in p:
            usb.add(("%04x" % p["idVendor"], "%04x" % p["idProduct"]))
    out = {}
    if pci:
        out["pci"] = [{"vendor": v, "device": d} for v, d in sorted(pci)]
    if usb:
        out["usb"] = [{"vendor": v, "product": p} for v, p in sorted(usb)]
    return out

spec = json.load(open(listing, encoding="utf-8"))
for e in spec:
    e["kext"] += ".kext"
    if "match" not in e:
        with open(os.path.join(kexts, e["kext"], "Contents/Info.plist"), "rb") as f:
            e["match"] = matches(plistlib.load(f))
        if not e["match"]:
            sys.exit("drivers-release.sh: no ids for " + e["kext"] + ": give it a \"match\" in drivers.json")
json.dump(spec, sys.stdout, indent=1)
PY

"$here/drivers-update.sh" ${pass[@]+"${pass[@]}"} "${args[0]}" "${args[1]}" "${args[2]}" "$tmp/kexts/spec.json"
