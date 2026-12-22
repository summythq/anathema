#!/usr/bin/env bash
# Builds the assets of a drivers release (tag drivers-vX.Y.Z): manifest.json, its Ed25519 signature
# manifest.json.sig and one <name>.kext.tar per driver. Upload everything in <out-dir> to the release.
#
#   drivers-update.sh [--notes FILE] [--min-from V] <version> <out-dir> <key.pem> <spec.json>
#
# spec.json is a list, one entry per driver. A relative kext path is relative to spec.json.
#   [{"kext": "build/Net.kext", "match": {"pci": [{"vendor": "10ec", "device": "8125", "subsystem": "1043:87d7"}]}}]
# A driver may also carry what the installer shows and needs (manifest.rs DriverInfo, docs/anathema-drivers.md): "id",
# "title", "description", "tested" ("pc" or "vm"), "pci_class", "needs", "conflicts" and "boot_args". "id" defaults to
# the kext's bundle id.
# match also takes "acpi": ["PNP0C50"], "usb": [{"vendor": "0bda", "product": "8153"}] and
# "cpu": {"vendor": "AuthenticAMD", "features": ["avx2"]}. Any rule within a kind matches, every kind must match.
# The key is the Ed25519 private key in PEM that system-update.sh uses.
set -euo pipefail

die() { echo "drivers-update.sh: $*" >&2; exit 1; }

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
[ ${#args[@]} -eq 4 ] || die "usage: drivers-update.sh [--notes FILE] [--min-from V] <version> <out-dir> <key.pem> <spec.json>"
version=${args[0]}
out=${args[1]}
key=${args[2]}
spec=${args[3]}

[[ $version =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || die "version must look like 1.2.3"
[ -z "$min_from" ] || [[ $min_from =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || die "--min-from must look like 1.2.3"
[ -f "$key" ] || die "no key file $key"
[ -z "$notes_file" ] || [ -f "$notes_file" ] || die "no notes file $notes_file"
[ -f "$spec" ] || die "no spec file $spec"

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

# every kext is checked before anything is packed
python3 -I - "$spec" > "$tmp/kexts.tsv" <<'PY'
import json, os, plistlib, re, stat, sys

def die(msg):
    sys.exit("drivers-update.sh: " + msg)

# the clients' rules (crates/anathema-update/src/manifest.rs check_match): a null counts as absent
def hex4(s):
    return isinstance(s, str) and re.fullmatch(r"[0-9a-f]{4}", s) is not None

def name(s):
    return isinstance(s, str) and re.fullmatch(r"[A-Za-z0-9._-]{1,32}", s) is not None and s.strip(".") != ""

def obj(v, allowed, required=()):
    return isinstance(v, dict) and set(v) <= set(allowed) and all(v.get(k) is not None for k in required)

def rules(v, each):
    return isinstance(v, list) and len(v) > 0 and all(each(x) for x in v)

def pci(v):
    if not obj(v, ("vendor", "device", "subsystem"), ("vendor", "device")):
        return False
    sub = v.get("subsystem")
    ids = sub.split(":") if isinstance(sub, str) else []
    return hex4(v["vendor"]) and hex4(v["device"]) and (sub is None or (len(ids) == 2 and all(map(hex4, ids))))

def usb(v):
    return obj(v, ("vendor", "product"), ("vendor", "product")) and hex4(v["vendor"]) and hex4(v["product"])

def cpu(v):
    if not obj(v, ("vendor", "features")) or all(x is None for x in v.values()):
        return False
    vendor, features = v.get("vendor"), v.get("features")
    return (vendor is None or name(vendor)) and (
        features is None or rules(features, lambda f: name(f) and not any(c.isupper() for c in f)))

def match_ok(m):
    kinds = {"pci": lambda v: rules(v, pci), "usb": lambda v: rules(v, usb), "acpi": lambda v: rules(v, name), "cpu": cpu}
    if not obj(m, kinds) or all(v is None for v in m.values()):
        return False
    return all(v is None or kinds[k](v) for k, v in m.items())

spec = sys.argv[1]
entries = json.load(open(spec, encoding="utf-8"))
if not isinstance(entries, list) or not 1 <= len(entries) <= 32:
    die("the spec is a list of 1 to 32 drivers")
seen = set()
for e in entries:
    extra = {"id", "title", "description", "tested", "pci_class", "needs", "conflicts", "boot_args", "kdk"}
    if not isinstance(e, dict) or not {"kext", "match"} <= set(e) <= {"kext", "match"} | extra:
        die('each driver has "kext" and "match", and may have ' + ", ".join(sorted(extra)))
    def text(v, most):
        return isinstance(v, str) and 0 < len(v.encode()) <= most and not any(ord(c) < 32 or ord(c) == 127 for c in v)
    def ids(v):
        return isinstance(v, list) and len(v) <= 16 and all(isinstance(i, str) and re.fullmatch(r"[A-Za-z0-9._-]{1,128}", i) for i in v)
    checks = {"id": lambda v: ids([v]), "title": lambda v: text(v, 80), "description": lambda v: text(v, 200),
              "tested": lambda v: v in ("pc", "vm"), "kdk": lambda v: text(v, 16), "needs": ids, "conflicts": ids,
              "pci_class": lambda v: isinstance(v, list) and len(v) <= 16 and all(isinstance(c, str) and re.fullmatch(r"[0-9a-f]{4}([0-9a-f]{2})?", c) for c in v),
              # the engine's allowlist (crates/anathema-core/src/drivers.rs BOOT_ARGS_ALLOWED)
              "boot_args": lambda v: isinstance(v, list) and all(a in ("anacpi_events=1",) for a in v)}
    for k in extra & set(e):
        if not checks[k](e[k]):
            die("bad " + k + " for " + str(e["kext"]))
    if not match_ok(e["match"]):
        die("bad match for " + str(e["kext"]))
    path = os.path.normpath(os.path.join(os.path.dirname(os.path.abspath(spec)), e["kext"]))
    # not "name": that is the rule function match_ok needs for the next driver
    bundle = os.path.basename(path)
    if not re.fullmatch(r"[A-Za-z0-9_-][A-Za-z0-9._-]{0,54}\.kext", bundle) or "\t" in path or "\n" in path:
        die("bad kext name " + bundle)
    if bundle.lower() in seen:
        die(bundle + " is listed twice")
    seen.add(bundle.lower())
    # only real folders and files, checked before anything is opened: a link could reach outside the bundle
    def plain(p, kind):
        if not kind(os.lstat(p).st_mode):
            die(p + " is a link or a special file, which is not allowed")
    if os.path.lexists(path):
        plain(path, stat.S_ISDIR)
        for folder, folders, files in os.walk(path):
            for n in folders:
                plain(os.path.join(folder, n), stat.S_ISDIR)
            for n in files:
                plain(os.path.join(folder, n), stat.S_ISREG)
    if not os.path.isfile(os.path.join(path, "Contents/Info.plist")):
        die(path + " is not a kext bundle")
    # plug-ins inside the bundle count too: no Apple driver ever goes into a release
    for folder, _, files in os.walk(path):
        if "Info.plist" in files:
            with open(os.path.join(folder, "Info.plist"), "rb") as f:
                ident = str(plistlib.load(f).get("CFBundleIdentifier", ""))
            if ident.lower().startswith("com.apple."):
                die(ident + " is an Apple bundle identifier, which is not allowed")
    print(path + "\t" + bundle)
PY

names=()
while IFS=$'\t' read -r path name; do
    [ -z "$(find "$path" -type f -links +1)" ] || die "$path has hard linked files"
    # ustar has no extended attributes and no sparse records; COPYFILE_DISABLE stops the ._ files
    COPYFILE_DISABLE=1 tar --format ustar --exclude '._*' --exclude .DS_Store \
        -cf "$out/$name.tar" -C "$(dirname "$path")" "$name"
    names+=("$name.tar")
done < "$tmp/kexts.tsv"

python3 -I - "$version" "$min_from" "$notes_file" "$spec" "$out" <<'PY'
import hashlib, json, os, plistlib, sys, datetime
version, min_from, notes_file, spec, out = sys.argv[1:]
notes = open(notes_file, encoding="utf-8").read().strip() if notes_file else ""
files = []
for e in json.load(open(spec, encoding="utf-8")):
    name = os.path.basename(os.path.normpath(e["kext"])) + ".tar"
    data = open(os.path.join(out, name), "rb").read()
    if len(data) > 256 * 1024 * 1024:
        sys.exit("drivers-update.sh: " + name + " is larger than 256 MiB")
    entry = {"name": name, "target": "esp:anathema/drivers/" + name, "sha256": hashlib.sha256(data).hexdigest(),
             "size": len(data), "component": "kexts", "match": e["match"]}
    kext = os.path.join(os.path.dirname(os.path.abspath(spec)), e["kext"])
    with open(os.path.join(os.path.normpath(kext), "Contents/Info.plist"), "rb") as f:
        entry["id"] = plistlib.load(f)["CFBundleIdentifier"]
    if "id" in e and e["id"] != entry["id"]:
        sys.exit("drivers-update.sh: " + name + ": id is not the kext's bundle id")
    entry.update({k: v for k, v in e.items() if k not in ("kext", "match", "id")})
    files.append(entry)
m = {"format": 1, "kind": "drivers", "version": version,
     "released": datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%d"),
     "notes": notes}
if min_from:
    m["min_from"] = min_from
m["files"] = files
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

echo "drivers-v$version assets in $out (signature verified):"
for f in manifest.json manifest.json.sig "${names[@]}"; do
    printf '  %s (%s bytes)\n' "$f" "$(wc -c < "$out/$f" | tr -d ' ')"
done
