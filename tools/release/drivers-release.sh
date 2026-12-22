#!/usr/bin/env bash
# Builds the drivers release folder (tag drivers-vX.Y.Z) from this repository: the kexts listed in drivers.json,
# packed and signed by drivers-update.sh. Nothing is uploaded.
#
#   drivers-release.sh [--kdk CACHE] [--kexts DIR] [--notes FILE] <version> <out-dir> <key.pem>
#
# --kdk CACHE is an `anathema-core build --cache` folder that holds the unpacked KDK. With it every driver is linked
# against that KDK (anathema-core's the_real_collections test, so cargo is needed) and one that does not link cleanly
# stops the release before anything reaches <out-dir>. Without it the release is NOT link checked.
# --kexts DIR takes prebuilt Anathema*.kext from DIR. Without it they are built here: with Xcode's tools on a Mac, or
# with tools/m27/kext/portable on Linux (see there). A copy is built, so the source folders stay clean. AnathemaRGE's
# build downloads Realtek's microcode (fetch_firmware.py); its licence goes into that kext.
# A kext's "match" comes from the ids in its Info.plist unless drivers.json gives one.
set -euo pipefail

die() { echo "drivers-release.sh: $*" >&2; exit 1; }
here=$(cd "$(dirname "$0")" && pwd)
src=$here/../m27/kext

kexts=""
kdk=""
pass=()
args=()
while [ $# -gt 0 ]; do
    case "$1" in
        --kdk) [ $# -ge 2 ] || die "--kdk needs a folder"; kdk=$2; shift 2 ;;
        --kexts) [ $# -ge 2 ] || die "--kexts needs a folder"; kexts=$2; shift 2 ;;
        --notes) [ $# -ge 2 ] || die "--notes needs a file"; pass+=(--notes "$2"); shift 2 ;;
        --*) die "unknown option $1" ;;
        *) args+=("$1"); shift ;;
    esac
done
[ ${#args[@]} -eq 3 ] || die "usage: drivers-release.sh [--kdk CACHE] [--kexts DIR] [--notes FILE] <version> <out-dir> <key.pem>"
[ -f "${args[2]}" ] || die "no key file ${args[2]}"
build=""
if [ -n "$kdk" ]; then
    build=$(sed -n '/KDK_27: Kdk/,/};/s/.*build: "\([^"]*\)".*/\1/p' "$here/../../crates/anathema-media/src/kdk/pin.rs")
    [ -n "$build" ] || die "no pinned KDK build in pin.rs"
    # the test would download a missing KDK: better to say so
    [ -d "$kdk/kdk/$build" ] || die "no KDK $build in $kdk/kdk"
    command -v cargo >/dev/null || die "--kdk needs cargo"
fi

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

python3 -I - "$here/drivers.json" "$tmp/kexts" "$build" > "$tmp/kexts/spec.json" <<'PY'
import json, os, plistlib, sys
listing, kexts, kdk = sys.argv[1:]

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
    if kdk:
        e["kdk"] = kdk
    if "match" not in e:
        with open(os.path.join(kexts, e["kext"], "Contents/Info.plist"), "rb") as f:
            e["match"] = matches(plistlib.load(f))
        if not e["match"]:
            sys.exit("drivers-release.sh: no ids for " + e["kext"] + ": give it a \"match\" in drivers.json")
json.dump(spec, sys.stdout, indent=1)
PY

if [ -z "$build" ]; then
    "$here/drivers-update.sh" ${pass[@]+"${pass[@]}"} "${args[0]}" "${args[1]}" "${args[2]}" "$tmp/kexts/spec.json"
    cat >&2 <<'WARN'

************************************************************************
  NOT LINK CHECKED: no --kdk was given, so nothing shows that these
  drivers link against macOS. Do not publish this release like this.
************************************************************************
WARN
    exit 0
fi

"$here/drivers-update.sh" ${pass[@]+"${pass[@]}"} "${args[0]}" "$tmp/release" "${args[2]}" "$tmp/kexts/spec.json"

# the collection the drivers go on top of needs the installer's own kexts (kc.rs: the three it cannot build without,
# then OPTIONAL_KEXTS)
mkdir -p "$tmp/assets" "$tmp/cache/kdk"
for k in Accel ACPIPlatform AMFI USBMap EM IGC RE HDA FB; do
    k=Anathema$k
    if [ -n "$kexts" ] && [ -d "$kexts/$k.kext" ]; then
        cp -R "$kexts/$k.kext" "$tmp/assets/"
        continue
    fi
    [ -d "$tmp/src" ] || cp -R "$src" "$tmp/src"
    echo "building $k" >&2
    bash "$tmp/src/$k/build.sh" > "$tmp/$k.log" 2>&1 || { tail -20 "$tmp/$k.log" >&2; die "$k did not build"; }
    cp -R "$tmp/src/$k/$k.kext" "$tmp/assets/"
done
ln -s "$(cd "$kdk/kdk/$build" && pwd)" "$tmp/cache/kdk/$build"
echo "linking every driver against KDK $build" >&2
public=$(openssl pkey -in "${args[2]}" -pubout -outform DER | tail -c 32 | base64)
(cd "$here/../.." && ANATHEMA_KC_OUT="$tmp/kc" ANATHEMA_KC_CACHE="$tmp/cache" ANATHEMA_KC_ASSETS="$tmp/assets" \
    ANATHEMA_KC_DRIVERS="$tmp/release" ANATHEMA_KC_KEY="$public" \
    cargo test --locked --release -p anathema-core --lib the_real_collections -- --ignored --nocapture) > "$tmp/link.log" 2>&1 \
    && grep -q '^test result: ok. 1 passed' "$tmp/link.log" \
    || { grep -E 'drivers-skipped|panicked|^error' -A3 "$tmp/link.log" | cut -c1-600 >&2; die "a driver does not link: nothing was written to ${args[1]}"; }

mkdir -p "${args[1]}"
cp "$tmp/release/"* "${args[1]}/"
echo "link checked against KDK $build: copied to ${args[1]}"
