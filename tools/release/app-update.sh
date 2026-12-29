#!/usr/bin/env bash
# Builds the assets of an app update release (tag app-vX.Y.Z): manifest.json, its Ed25519 signature
# manifest.json.sig and Anathema.app.tar. Upload everything in <out-dir> to the release.
#
#   app-update.sh [--notes FILE] [--min-from V] <version> <out-dir> <key.pem> <path/to/Anathema.app>
#
# The bundle must be the one that runs on the installed machines (x86_64) and carry <version> in its Info.plist.
# The key is the Ed25519 private key in PEM that system-update.sh uses.
set -euo pipefail

die() { echo "app-update.sh: $*" >&2; exit 1; }

notes_file=""
min_from=""
args=()
while [ $# -gt 0 ]; do
    case "$1" in
        --notes) [ $# -ge 2 ] || die "--notes needs a file"; notes_file=$2; shift 2 ;;
        --min-from) [ $# -ge 2 ] || die "--min-from needs a version"; min_from=$2; shift 2 ;;
        --*) die "unknown option $1" ;;
        *) args+=("$1"); shift ;;
    esac
done
[ ${#args[@]} -eq 4 ] || die "usage: app-update.sh [--notes FILE] [--min-from V] <version> <out-dir> <key.pem> <path/to/Anathema.app>"
version=${args[0]}
out=${args[1]}
key=${args[2]}
app=${args[3]%/}

[[ $version =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || die "version must look like 1.2.3"
[ -z "$min_from" ] || [[ $min_from =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || die "--min-from must look like 1.2.3"
[ -f "$key" ] || die "no key file $key"
[ -z "$notes_file" ] || [ -f "$notes_file" ] || die "no notes file $notes_file"
[ "$(basename "$app")" = Anathema.app ] && [ -f "$app/Contents/Info.plist" ] || die "$app is not an Anathema.app bundle"
[ -z "$(find "$app" -type f -links +1)" ] || die "$app has hard linked files, which the updater refuses"
have=$(python3 -I -c 'import plistlib, sys; print(plistlib.load(open(sys.argv[1], "rb")).get("CFBundleShortVersionString", ""))' "$app/Contents/Info.plist")
[ "$have" = "$version" ] || die "the app says version $have, not $version"

# PCs run x86_64. The header is read here because lipo is not on every release machine.
python3 -I - "$app/Contents/MacOS" <<'PY'
import os, struct, sys
X86_64 = 0x01000007

def has_x86_64(path):
    if not os.path.isfile(path):
        return False
    with open(path, "rb") as f:
        head = f.read(4096)
    if len(head) < 8:
        return False
    if head[:4] == b"\xcf\xfa\xed\xfe":  # thin, 64 bit, little endian
        return struct.unpack_from("<I", head, 4)[0] == X86_64
    magic, count = struct.unpack_from(">II", head)
    size = {0xcafebabe: 20, 0xcafebabf: 32}.get(magic)  # universal
    if size is None or count > 30 or len(head) < 8 + count * size:
        return False
    return any(struct.unpack_from(">I", head, 8 + i * size)[0] == X86_64 for i in range(count))

for name in ("Anathema", "anathema-update-helper", "anathema-flash"):
    if not has_x86_64(os.path.join(sys.argv[1], name)):
        sys.exit(f"app-update.sh: Contents/MacOS/{name} has no x86_64 slice")
PY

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

# ustar has no extended attributes and no sparse records; COPYFILE_DISABLE stops the ._ files
COPYFILE_DISABLE=1 tar --format ustar --exclude '._*' --exclude .DS_Store \
    -cf "$out/Anathema.app.tar" -C "$(dirname "$app")" Anathema.app

python3 -I - "$version" "$min_from" "$notes_file" "$out" <<'PY'
import hashlib, json, os, sys, datetime
version, min_from, notes_file, out = sys.argv[1:]
notes = open(notes_file, encoding="utf-8").read().strip() if notes_file else ""
data = open(os.path.join(out, "Anathema.app.tar"), "rb").read()
if len(data) > 256 * 1024 * 1024:
    sys.exit("app-update.sh: the tar is larger than 256 MiB")
m = {"format": 1, "kind": "app", "version": version,
     "released": datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%d"),
     "notes": notes}
if min_from:
    m["min_from"] = min_from
m["files"] = [{"name": "Anathema.app.tar", "target": "app:Anathema.app",
               "sha256": hashlib.sha256(data).hexdigest(), "size": len(data), "component": "app"}]
with open(os.path.join(out, "manifest.json"), "w", encoding="utf-8") as f:
    json.dump(m, f, ensure_ascii=False, separators=(",", ":"))
PY

openssl pkeyutl -sign -inkey "$key" -rawin -in "$out/manifest.json" -out "$tmp/sig.bin"
[ "$(wc -c < "$tmp/sig.bin" | tr -d ' ')" = 64 ] || die "signature is not 64 bytes, is $key an Ed25519 key?"
base64 < "$tmp/sig.bin" | tr -d '\n' > "$out/manifest.json.sig"
echo >> "$out/manifest.json.sig"

# check it against the matching public key before anyone uploads it
openssl pkey -in "$key" -pubout -out "$tmp/pub.pem"
openssl pkeyutl -verify -pubin -inkey "$tmp/pub.pem" -rawin -in "$out/manifest.json" -sigfile "$tmp/sig.bin" >/dev/null \
    || die "the signature does not verify"

echo "app-v$version assets in $out (signature verified):"
for f in manifest.json manifest.json.sig Anathema.app.tar; do
    printf '  %s (%s bytes)\n' "$f" "$(wc -c < "$out/$f" | tr -d ' ')"
done
