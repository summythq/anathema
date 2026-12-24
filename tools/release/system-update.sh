#!/usr/bin/env bash
# Builds the assets of a system update release (tag system-vX.Y.Z): manifest.json, its Ed25519
# signature manifest.json.sig and a copy of every file. Upload everything in <out-dir> to the release.
#
#   system-update.sh [--notes FILE] [--min-from V] [--macos-version V --macos-build B]
#                    <version> <out-dir> <key.pem> <file>=<target>[:component] ...
#
# --macos-version and --macos-build (together, for example 27.3 and 26C62) say which macOS build the files are for.
# Machines on another build are not given them as an ordinary update.
# target is esp:EFI/BOOT/BOOTX64.EFI or esp:anathema/<name>; component is
# loader|kernel|kexts|boot-args|other (default other). The key is an Ed25519 private key in PEM.
set -euo pipefail

die() { echo "system-update.sh: $*" >&2; exit 1; }

notes_file=""
min_from=""
macos_version=""
macos_build=""
args=()
while [ $# -gt 0 ]; do
    case "$1" in
        --notes) [ $# -ge 2 ] || die "--notes needs a file"; notes_file=$2; shift 2 ;;
        --min-from) [ $# -ge 2 ] || die "--min-from needs a version"; min_from=$2; shift 2 ;;
        --macos-version) [ $# -ge 2 ] || die "--macos-version needs a version"; macos_version=$2; shift 2 ;;
        --macos-build) [ $# -ge 2 ] || die "--macos-build needs a build"; macos_build=$2; shift 2 ;;
        --*) die "unknown option $1" ;;
        *) args+=("$1"); shift ;;
    esac
done
[ ${#args[@]} -ge 4 ] || die "usage: system-update.sh [--notes FILE] [--min-from V] [--macos-version V --macos-build B] <version> <out-dir> <key.pem> <file>=<target>[:component] ..."
version=${args[0]}
out=${args[1]}
key=${args[2]}
specs=("${args[@]:3}")

# A loader update may only reach systems whose update helper knows that our loader can be at EFI/Anathema/BOOTX64.EFI
# (installations beside another system). An older helper writes EFI/BOOT/BOOTX64.EFI, which brings back the file the
# installer keeps away from that path so the PC does not start macOS by itself. 0.1.1 is the system update that carries
# that helper; it has no loader in it.
FIRST_WITH_HELPER=0.1.1
for spec in "${specs[@]}"; do
    if [[ $spec == *=esp:EFI/BOOT/BOOTX64.EFI* ]]; then
        [ -n "$min_from" ] && [ "$(printf '%s\n%s\n' "$FIRST_WITH_HELPER" "$min_from" | sort -V | head -1)" = "$FIRST_WITH_HELPER" ] ||
            die "a loader update needs --min-from $FIRST_WITH_HELPER or later: older update helpers put the loader back on the removable path"
    fi
done

[[ $version =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || die "version must look like 1.2.3"
[ -z "$min_from" ] || [[ $min_from =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || die "--min-from must look like 1.2.3"
if [ -n "$macos_version$macos_build" ]; then
    [[ $macos_version =~ ^[0-9]{1,4}(\.[0-9]{1,4}){0,2}$ ]] || die "--macos-version must look like 27.3, and goes with --macos-build"
    [[ $macos_build =~ ^[0-9]{1,3}[A-Z][0-9]{1,5}[a-z]?$ ]] || die "--macos-build must look like 26C62, and goes with --macos-version"
fi
[ -f "$key" ] || die "no key file $key"
[ -z "$notes_file" ] || [ -f "$notes_file" ] || die "no notes file $notes_file"
[ ${#specs[@]} -le 32 ] || die "at most 32 files"

# raw Ed25519 signing needs OpenSSL 3 or newer (LibreSSL, the macOS default, cannot do it)
ver=$(openssl version)
case $ver in
    OpenSSL\ *) major=${ver#OpenSSL }; major=${major%%.*} ;;
    *) die "need OpenSSL 3 or newer, found: $ver (try: brew install openssl)" ;;
esac
[ "$major" -ge 3 ] 2>/dev/null || die "need OpenSSL 3 or newer, found: $ver"

if command -v sha256sum >/dev/null 2>&1; then
    sha() { sha256sum "$1" | cut -d' ' -f1; }
else
    sha() { shasum -a 256 "$1" | cut -d' ' -f1; }
fi

mkdir -p "$out"
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
rows="$tmp/files.tsv"
: > "$rows"
names=()
for spec in "${specs[@]}"; do
    [[ $spec == *=* ]] || die "bad file spec $spec (want file=target[:component])"
    path=${spec%%=*}
    rest=${spec#*=}
    component=other
    if [[ $rest =~ ^(esp:[^:]+):([a-z-]+)$ ]]; then
        rest=${BASH_REMATCH[1]}
        component=${BASH_REMATCH[2]}
    fi
    [ -f "$path" ] || die "no such file $path"
    name=$(basename "$path")
    [[ $name =~ ^[A-Za-z0-9._-]{1,64}$ ]] || die "bad asset name $name"
    for n in ${names[@]+"${names[@]}"}; do [ "$n" != "$name" ] || die "two files are named $name"; done
    names+=("$name")
    cp "$path" "$out/$name"
    printf '%s\t%s\t%s\t%s\t%s\n' "$name" "$rest" "$(sha "$path")" "$(wc -c < "$path" | tr -d ' ')" "$component" >> "$rows"
done

python3 -I - "$version" "$min_from" "$notes_file" "$rows" "$out/manifest.json" "$macos_version" "$macos_build" <<'PY'
import json, sys, datetime
version, min_from, notes_file, rows, dest, macos_version, macos_build = sys.argv[1:]
notes = open(notes_file, encoding="utf-8").read().strip() if notes_file else ""
files = []
for line in open(rows, encoding="utf-8"):
    name, target, sha, size, comp = line.rstrip("\n").split("\t")
    files.append({"name": name, "target": target, "sha256": sha, "size": int(size), "component": comp})
m = {"format": 1, "version": version,
     "released": datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%d"),
     "notes": notes}
if min_from:
    m["min_from"] = min_from
if macos_build:
    m["macos"] = {"version": macos_version, "build": macos_build}
m["files"] = files
with open(dest, "w", encoding="utf-8") as f:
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

echo "system-v$version assets in $out (signature verified):"
{ echo manifest.json; echo manifest.json.sig; for n in "${names[@]}"; do echo "$n"; done; } | while read -r f; do
    printf '  %s (%s bytes)\n' "$f" "$(wc -c < "$out/$f" | tr -d ' ')"
done
