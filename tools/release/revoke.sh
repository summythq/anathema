#!/usr/bin/env bash
# Builds the list of withdrawn updates: revoked.json and its Ed25519 signature revoked.json.sig.
# Upload both to the release tagged `revoked`, replacing the files that are there.
#
#   revoke.sh <out-dir> <key.pem> --serial N [--system v,v] [--app v,v] [--drivers v,v]
#
# The list replaces the last one, so name every version that is still withdrawn. N is a whole number that
# goes up with every publish: a Mac refuses a list with a lower number than one it has already seen.
# The key is the Ed25519 private key in PEM that system-update.sh uses.
set -euo pipefail

die() { echo "revoke.sh: $*" >&2; exit 1; }

serial=""
system=""
app=""
drivers=""
args=()
while [ $# -gt 0 ]; do
    case "$1" in
        --serial) [ $# -ge 2 ] || die "--serial needs a number"; serial=$2; shift 2 ;;
        --system) [ $# -ge 2 ] || die "--system needs versions"; system=$2; shift 2 ;;
        --app) [ $# -ge 2 ] || die "--app needs versions"; app=$2; shift 2 ;;
        --drivers) [ $# -ge 2 ] || die "--drivers needs versions"; drivers=$2; shift 2 ;;
        --*) die "unknown option $1" ;;
        *) args+=("$1"); shift ;;
    esac
done
[ ${#args[@]} -eq 2 ] || die "usage: revoke.sh <out-dir> <key.pem> --serial N [--system v,v] [--app v,v] [--drivers v,v]"
out=${args[0]}
key=${args[1]}

[[ $serial =~ ^[1-9][0-9]{0,14}$ ]] || die "--serial must be a whole number of 1 or more"
part='(0|[1-9][0-9]{0,8})'
one="$part\\.$part\\.$part"
for list in "$system" "$app" "$drivers"; do
    [ -z "$list" ] || [[ $list =~ ^$one(,$one)*$ ]] || die "versions must look like 1.2.3 or 1.2.3,1.2.4, not $list"
done
[ -f "$key" ] || die "no key file $key"

# raw Ed25519 signing needs OpenSSL 3 or newer (LibreSSL, the macOS default, cannot do it)
ver=$(openssl version)
case $ver in
    OpenSSL\ *) major=${ver#OpenSSL }; major=${major%%.*} ;;
    *) die "need OpenSSL 3 or newer, found: $ver (try: brew install openssl)" ;;
esac
[ "$major" -ge 3 ] 2>/dev/null || die "need OpenSSL 3 or newer, found: $ver"

mkdir -p "$out"
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

python3 -I - "$serial" "$system" "$app" "$drivers" "$out" <<'PY'
import json, os, sys
serial, system, app, drivers, out = sys.argv[1:]
lists = {name: value.split(",") if value else [] for name, value in (("system", system), ("app", app), ("drivers", drivers))}
with open(os.path.join(out, "revoked.json"), "w", encoding="utf-8") as f:
    json.dump({"format": 1, "kind": "revoked", "serial": int(serial), "revoked": lists}, f, separators=(",", ":"))
PY

openssl pkeyutl -sign -inkey "$key" -rawin -in "$out/revoked.json" -out "$tmp/sig.bin"
[ "$(wc -c < "$tmp/sig.bin" | tr -d ' ')" = 64 ] || die "signature is not 64 bytes, is $key an Ed25519 key?"
base64 < "$tmp/sig.bin" | tr -d '\n' > "$out/revoked.json.sig"
echo >> "$out/revoked.json.sig"

# check it against the matching public key before anyone uploads it
openssl pkey -in "$key" -pubout -out "$tmp/pub.pem"
openssl pkeyutl -verify -pubin -inkey "$tmp/pub.pem" -rawin -in "$out/revoked.json" -sigfile "$tmp/sig.bin" >/dev/null \
    || die "the signature does not verify"

echo "revoked list $serial in $out (signature verified):"
printf '  %s\n' "$(cat "$out/revoked.json")"
