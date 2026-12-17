#!/usr/bin/env bash
# Signs a DRAFT GitHub release with the project's update key, on the machine that holds the key. The key never goes to
# CI, git or anywhere else; only the signatures are uploaded. This script never publishes a release.
#
#   tools/release/sign-sums.sh TAG
#
# It downloads the draft's files, checks that they match the sha256 sums listed in SHA256SUMS (and in the installer and
# core manifests), signs SHA256SUMS, installer-manifest.json and core-manifest.json (those the draft has), uploads each
# <file>.sig, then downloads them again and verifies them with the public key built into the installers.
#
# On an installer-vX.Y.Z release, line 1 of SHA256SUMS is `version: X.Y.Z` (the tag without installer-v), added here
# if missing, so the signed file says which release it belongs to and installers can refuse an older one.
#
# The format the installers verify: <file>.sig is base64 (one line) of the raw 64 byte Ed25519 signature over the exact
# bytes of <file>.
#
# Environment: ANATHEMA_UPDATE_KEY (private key, PEM), ANATHEMA_REPO (owner/name), OPENSSL (OpenSSL 3 or newer).
set -euo pipefail

die() { echo "sign-sums: $*" >&2; exit 1; }

[ $# -eq 1 ] && [ -n "$1" ] || die "usage: sign-sums.sh TAG"
tag=$1
root=$(cd "$(dirname "$0")/../.." && pwd)
repo=${ANATHEMA_REPO:-summythq/anathema}
key=${ANATHEMA_UPDATE_KEY:-$HOME/aiyansclaude-work/keys/anathema-update-ed25519.pem}
openssl=${OPENSSL:-openssl}

[ -f "$key" ] || die "no key file $key"
command -v gh > /dev/null || die "gh is not installed"
command -v python3 > /dev/null || die "python3 is not installed"
ver=$("$openssl" version) || die "cannot run $openssl"
case $ver in
    OpenSSL\ [3-9].*|OpenSSL\ [1-9][0-9].*) ;;
    *) die "need OpenSSL 3 or newer (LibreSSL cannot sign Ed25519 files), found: $ver (set OPENSSL=)" ;;
esac

# the public key every installer and updater in this checkout is built with: they must agree
# (some of these files are not on every branch: grep's exit status says nothing here)
keys=$(cd "$root" && { grep -hE '(PROJECT_KEY|projectKeyBase64|PUBLIC_KEY_B64|EMBEDDED_KEY_B64)[^"]*"[A-Za-z0-9+/]{43}="' \
    installers/linux/src/update.rs installers/macos/Sources/AnathemaKit/Update.swift \
    installers/macos/Sources/AnathemaKit/SystemUpdate.swift \
    installers/windows/Bridge/src/signed.rs crates/anathema-update/src/lib.rs 2> /dev/null || true; } |
    { grep -oE '"[A-Za-z0-9+/]{43}="' || true; } | tr -d '"' | sort -u)
[ -n "$keys" ] || die "found no public key in the installers' sources under $root"
[ "$(printf '%s\n' "$keys" | wc -l | tr -d ' ')" = 1 ] || die "the installers embed different public keys"

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

# refuse the wrong key before touching the release
"$openssl" pkey -in "$key" -pubout -outform DER -out "$tmp/own.der" || die "cannot read the key in $key"
[ "$(tail -c 32 "$tmp/own.der" | base64 | tr -d '\n')" = "$keys" ] || die "$key is not the key the installers trust"
# DER header of an Ed25519 public key, then the 32 raw bytes
{ printf '\060\052\060\005\006\003\053\145\160\003\041\000'; printf '%s' "$keys" | "$openssl" base64 -d -A; } > "$tmp/pub.der"

verify() { # file signature-file
    "$openssl" base64 -d -A -in <(tr -d '\n' < "$2") -out "$tmp/check.bin" &&
        "$openssl" pkeyutl -verify -pubin -inkey "$tmp/pub.der" -keyform DER -rawin -in "$1" -sigfile "$tmp/check.bin" > /dev/null
}

is_draft() { [ "$(gh release view "$tag" --repo "$repo" --json isDraft --jq .isDraft)" = true ]; }
is_draft || die "$tag in $repo is not a draft release (or does not exist): not signing"

gh release download "$tag" --repo "$repo" --dir "$tmp/assets"

# every digest the files to be signed name must be that of the uploaded file
python3 -I - "$tag" "$tmp/assets" <<'PY'
import hashlib, json, os, sys
tag, d = sys.argv[1:]
def die(m):
    sys.exit("sign-sums: " + m)
def digest(name):
    if os.path.basename(name) != name or not os.path.isfile(os.path.join(d, name)):
        die(f"{name} is listed but is not a file of the release")
    h = hashlib.sha256()
    with open(os.path.join(d, name), "rb") as f:
        for b in iter(lambda: f.read(1 << 20), b""):
            h.update(b)
    return h.hexdigest()
listed = []
sums = os.path.join(d, "SHA256SUMS")
if os.path.isfile(sums):
    lines = open(sums, "rb").read().decode("utf-8").split("\n")
    if tag.startswith("installer-v"):
        version = "version: " + tag.removeprefix("installer-v")
        found = [i for i, l in enumerate(lines) if l.strip().lower().startswith("version:")]
        if found:
            if found != [0] or lines[0] != version:
                die(f"SHA256SUMS must say `{version}` once, on line 1, with an LF ending")
            lines = lines[1:]
        else:
            with open(sums, "rb") as f:
                body = f.read()
            with open(sums, "wb") as f:
                f.write(version.encode() + b"\n" + body)
            open(os.path.join(os.path.dirname(d), "version-added"), "w").close()
    for line in lines:
        if line.strip():
            hexsum, _, name = line.strip().partition(" ")
            name = name.strip().removeprefix("*").removeprefix("./")
            listed.append((name, hexsum.lower()))
    if not listed:
        die("SHA256SUMS is empty")
elif tag.startswith("installer-v"):
    die("an installer release needs SHA256SUMS")
m = os.path.join(d, "installer-manifest.json")
if os.path.isfile(m):
    listed += list(json.load(open(m, encoding="utf-8")).get("sha256", {}).items())
m = os.path.join(d, "core-manifest.json")
if os.path.isfile(m):
    listed += [(b["name"], b["sha256"]) for b in json.load(open(m, encoding="utf-8")).get("bundles", {}).values()]
for name, want in listed:
    if digest(name) != want.lower():
        die(f"{name} does not match its listed sha256")
print(f"sign-sums: {len(listed)} listed digests match")
PY

signed=()
for name in SHA256SUMS installer-manifest.json core-manifest.json; do
    f="$tmp/assets/$name"
    [ -f "$f" ] || continue
    "$openssl" pkeyutl -sign -inkey "$key" -rawin -in "$f" -out "$tmp/sig.bin"
    [ "$(wc -c < "$tmp/sig.bin" | tr -d ' ')" = 64 ] || die "the signature of $name is not 64 bytes"
    { base64 < "$tmp/sig.bin" | tr -d '\n'; echo; } > "$tmp/$name.sig"
    verify "$f" "$tmp/$name.sig" || die "the signature of $name does not verify"
    signed+=("$name")
done
[ ${#signed[@]} -gt 0 ] || die "the release has nothing to sign (SHA256SUMS or a manifest)"

# still a draft, so nothing that is already public changes
is_draft || die "$tag was published meanwhile: not uploading"
if [ -e "$tmp/version-added" ]; then
    gh release upload "$tag" "$tmp/assets/SHA256SUMS" --repo "$repo" --clobber
fi
for name in "${signed[@]}"; do
    gh release upload "$tag" "$tmp/$name.sig" --repo "$repo" --clobber
done

# what GitHub now serves is what has to verify
for name in "${signed[@]}"; do
    gh release download "$tag" --repo "$repo" --dir "$tmp/again" --pattern "$name" --pattern "$name.sig" --clobber
    cmp -s "$tmp/again/$name" "$tmp/assets/$name" || die "the uploaded $name is not what was signed: do not publish $tag"
    verify "$tmp/again/$name" "$tmp/again/$name.sig" || die "the uploaded $name.sig does NOT verify: do not publish $tag"
    echo "sign-sums: $name.sig uploaded and verified"
done
echo "sign-sums: $tag is signed and still a draft"
