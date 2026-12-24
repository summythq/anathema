#!/usr/bin/env bash
# Builds the assets of a system update release (tag system-vX.Y.Z): manifest.json, its Ed25519
# signature manifest.json.sig and a copy of every file. Upload everything in <out-dir> to the release.
#
#   system-update.sh [--notes FILE] [--min-from V] [--macos-version V --macos-build B]
#                    <version> <out-dir> <key.pem> <file>=<target>[:component] ...
#
# --macos-version and --macos-build (together, for example 27.3 and 26C62) say which macOS build the files are for.
# Machines on another build are not given them as an ordinary update.
# --min-from is 0.2.0 when it is left out and a loader, kernel or kext collection is among the files, and no less is
# taken then: installs before 0.2.0 have no list of system programs for the new collection, and the loader would not
# start it. 0.2.0 also covers the loader's place: systems before 0.1.1 have an update helper that writes
# EFI/BOOT/BOOTX64.EFI, which brings back the file an installation beside another system keeps away from that path.
# --programs NEW OLD adds system programs to replace: NEW is a tree with just those (NEW/usr/libexec/x), OLD the system
# tree of the version before. Refused when one of them would lose its place on the list of system programs or its keychain
# items on an installed system (another signing identifier or designated requirement, or a second copy left out). Needs
# cargo, or a built pack-programs in PACK_PROGRAMS, and a kext collection among the files.
# target is esp:EFI/BOOT/BOOTX64.EFI or esp:anathema/<name>; component is
# loader|kernel|kexts|boot-args|other (default other). The key is an Ed25519 private key in PEM.
set -euo pipefail

die() { echo "system-update.sh: $*" >&2; exit 1; }

notes_file=""
min_from=""
macos_version=""
macos_build=""
programs_new=""
programs_old=""
args=()
while [ $# -gt 0 ]; do
    case "$1" in
        --notes) [ $# -ge 2 ] || die "--notes needs a file"; notes_file=$2; shift 2 ;;
        --min-from) [ $# -ge 2 ] || die "--min-from needs a version"; min_from=$2; shift 2 ;;
        --macos-version) [ $# -ge 2 ] || die "--macos-version needs a version"; macos_version=$2; shift 2 ;;
        --macos-build) [ $# -ge 2 ] || die "--macos-build needs a build"; macos_build=$2; shift 2 ;;
        --programs) [ $# -ge 3 ] || die "--programs needs two folders"; programs_new=$2; programs_old=$3; shift 3 ;;
        --*) die "unknown option $1" ;;
        *) args+=("$1"); shift ;;
    esac
done
[ ${#args[@]} -ge 4 ] || die "usage: system-update.sh [--notes FILE] [--min-from V] [--macos-version V --macos-build B] <version> <out-dir> <key.pem> <file>=<target>[:component] ..."
version=${args[0]}
out=${args[1]}
key=${args[2]}
specs=("${args[@]:3}")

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
# the first system version whose installs have the list (anathema-rootapply SYSTEM_VERSION, docs/companion-app.md)
BOOT_FROM=0.2.0
boot_files=
at_least() { # at_least A B: is version A B or newer?
    local a b i
    IFS=. read -ra a <<< "$1"; IFS=. read -ra b <<< "$2"
    for i in 0 1 2; do
        [ "$((10#${a[i]}))" = "$((10#${b[i]}))" ] || { [ "$((10#${a[i]}))" -gt "$((10#${b[i]}))" ]; return; }
    done
}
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
    case $(printf %s "$rest" | tr A-Z a-z) in esp:efi/boot/bootx64.efi|esp:anathema/xkc.bin|esp:anathema/xkernel) boot_files=1 ;; esac
    cp "$path" "$out/$name"
    printf '%s\t%s\t%s\t%s\t%s\n' "$name" "$rest" "$(sha "$path")" "$(wc -c < "$path" | tr -d ' ')" "$component" >> "$rows"
done

if [ -n "$programs_new" ]; then
    for n in ${names[@]+"${names[@]}"}; do [ "$n" != programs.tar ] || die "two files are named programs.tar"; done
    [ "${#specs[@]}" -lt 32 ] || die "at most 32 files"
    cut -f2 "$rows" | grep -qix 'esp:anathema/xkc.bin' || die "--programs needs a kext collection for esp:anathema/xkc.bin: the list of system programs is in it"
    if [ -n "${PACK_PROGRAMS:-}" ]; then pack=("$PACK_PROGRAMS")
    else pack=(cargo run -q --locked --manifest-path "$(dirname "$0")/../../Cargo.toml" -p anathema-update --bin pack-programs --); fi
    "${pack[@]}" "$programs_new" "$programs_old" "$out/programs.tar" || die "these programs cannot go into an update"
    names+=(programs.tar)
    printf '%s\t%s\t%s\t%s\t%s\n' programs.tar programs:programs.tar "$(sha "$out/programs.tar")" "$(wc -c < "$out/programs.tar" | tr -d ' ')" programs >> "$rows"
fi

if [ -n "$boot_files" ]; then
    min_from=${min_from:-$BOOT_FROM}
    at_least "$min_from" "$BOOT_FROM" || die "--min-from $min_from: a new loader, kernel or kext collection needs $BOOT_FROM or newer"
    at_least "$min_from" "$version" && die "no install could take version $version: these files need $min_from or newer, and an update must be newer than what is installed"
fi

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
