#!/usr/bin/env bash
# Signs the list of withdrawn updates and puts it on the release tagged `revoked`, on the machine that holds the key.
# The list is what revoke.sh writes; this adds the next serial, the entries already on the list, and the upload.
#
#   tools/release/sign-revoked.sh [--system v,v] [--app v,v] [--drivers v,v] [--replace] [--live]
#
# The versions named are added to those already withdrawn (--replace keeps only the ones named). The serial is one more
# than the highest ever used: the one on the release or the one recorded next to the key, whichever is higher. It is
# recorded before anything is uploaded, so a serial is never used twice.
#
# With no `revoked` release yet, this makes a DRAFT one: nobody sees it until it is published by hand. When the release
# is already published, the new list is live at once, so that needs --live.
#
# Environment: ANATHEMA_UPDATE_KEY (private key, PEM), ANATHEMA_REPO (owner/name), ANATHEMA_REVOKED_SERIAL (the record,
# default <key folder>/revoked-serial), OPENSSL (OpenSSL 3 or newer).
set -euo pipefail

die() { echo "sign-revoked: $*" >&2; exit 1; }

system=; app=; drivers=; replace=no; live=no
while [ $# -gt 0 ]; do
    case $1 in
        --system) [ $# -ge 2 ] || die "--system needs versions"; system=$2; shift 2 ;;
        --app) [ $# -ge 2 ] || die "--app needs versions"; app=$2; shift 2 ;;
        --drivers) [ $# -ge 2 ] || die "--drivers needs versions"; drivers=$2; shift 2 ;;
        --replace) replace=yes; shift ;;
        --live) live=yes; shift ;;
        *) die "usage: sign-revoked.sh [--system v,v] [--app v,v] [--drivers v,v] [--replace] [--live]" ;;
    esac
done

root=$(cd "$(dirname "$0")/../.." && pwd)
repo=${ANATHEMA_REPO:-summythq/anathema}
key=${ANATHEMA_UPDATE_KEY:-$HOME/aiyansclaude-work/keys/anathema-update-ed25519.pem}
[ -f "$key" ] || die "no key file $key"
record=${ANATHEMA_REVOKED_SERIAL:-$(dirname "$key")/revoked-serial}
openssl=${OPENSSL:-openssl}
command -v gh > /dev/null || die "gh is not installed"
ver=$("$openssl" version) || die "cannot run $openssl"
case $ver in
    OpenSSL\ [3-9].*|OpenSSL\ [1-9][0-9].*) ;;
    *) die "need OpenSSL 3 or newer, found: $ver (set OPENSSL=)" ;;
esac

keys=$(cd "$root" && { grep -hE '(projectKeyBase64|PUBLIC_KEY_B64)[^"]*"[A-Za-z0-9+/]{43}="' \
    crates/anathema-update/src/lib.rs installers/macos/Sources/AnathemaKit/SystemUpdate.swift 2> /dev/null || true; } |
    { grep -oE '"[A-Za-z0-9+/]{43}="' || true; } | tr -d '"' | sort -u)
[ -n "$keys" ] || die "found no public key in the sources under $root"
[ "$(printf '%s\n' "$keys" | wc -l | tr -d ' ')" = 1 ] || die "the sources embed different public keys"

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
# revoke.sh runs plain `openssl`: give it this one, and nothing else from the folder it lives in
mkdir "$tmp/bin"
ln -s "$(command -v "$openssl")" "$tmp/bin/openssl"
PATH=$tmp/bin:$PATH
openssl=$tmp/bin/openssl
"$openssl" pkey -in "$key" -pubout -outform DER -out "$tmp/own.der" || die "cannot read the key in $key"
[ "$(tail -c 32 "$tmp/own.der" | base64 | tr -d '\n')" = "$keys" ] || die "$key is not the key the updaters trust"
{ printf '\060\052\060\005\006\003\053\145\160\003\041\000'; printf '%s' "$keys" | "$openssl" base64 -d -A; } > "$tmp/pub.der"

verify() { # folder holding revoked.json and revoked.json.sig
    "$openssl" base64 -d -A -in <(tr -d '\n' < "$1/revoked.json.sig") -out "$tmp/check.bin" &&
        "$openssl" pkeyutl -verify -pubin -inkey "$tmp/pub.der" -keyform DER -rawin -in "$1/revoked.json" -sigfile "$tmp/check.bin" > /dev/null
}

# what is published now (or waiting in the draft)
state=none
if draft=$(gh release view revoked --repo "$repo" --json isDraft --jq .isDraft 2> "$tmp/view.err"); then
    if [ "$draft" = true ]; then state=draft; else state=published; fi
else
    grep -qi 'release not found' "$tmp/view.err" || die "cannot look up the release: $(cat "$tmp/view.err")"
fi
[ "$state" != published ] || [ "$live" = yes ] || die "the revoked release is published, so a new list is live at once: add --live"

last=0
if [ -f "$record" ]; then
    last=$(tr -d '[:space:]' < "$record")
    [[ $last =~ ^[0-9]{1,15}$ ]] || die "$record does not hold a number"
fi
old_system=; old_app=; old_drivers=
if [ "$state" != none ]; then
    gh release download revoked --repo "$repo" --dir "$tmp/old" --pattern revoked.json --pattern revoked.json.sig ||
        die "the release has no list to carry on from: fix or delete the release by hand"
    verify "$tmp/old" || die "the list on the release is not signed with this key: not building on it"
    { read -r seen; read -r old_system; read -r old_app; read -r old_drivers; } < <(python3 -I - "$tmp/old/revoked.json" <<'PY'
import json, sys
l = json.load(open(sys.argv[1], encoding="utf-8"))
print(int(l["serial"]))
for k in ("system", "app", "drivers"):
    print(",".join(l["revoked"][k]))
PY
    )
    [ "$seen" -le "$last" ] || last=$seen
fi
serial=$((last + 1))

merge() { # old new
    if [ "$replace" = yes ]; then printf '%s' "$2"; return; fi
    printf '%s,%s' "$1" "$2" | tr ',' '\n' | awk 'NF && !seen[$0]++' | paste -sd, -
}
args=(--serial "$serial")
for c in system app drivers; do
    o=old_$c
    v=$(merge "${!o}" "${!c}")
    [ -z "$v" ] || args+=("--$c" "$v")
done

# recorded first: a serial that might have been signed is never handed out again
echo "$serial" > "$record" || die "cannot write $record"
"$root/tools/release/revoke.sh" "$tmp/new" "$key" "${args[@]}"
verify "$tmp/new" || die "the new list does not verify with the updaters' key"

if [ "$state" = none ]; then
    gh release create revoked "$tmp/new/revoked.json" "$tmp/new/revoked.json.sig" --repo "$repo" --draft --latest=false \
        --title "Withdrawn updates" --notes "revoked.json and its signature. The updaters read them from this tag."
else
    gh release upload revoked "$tmp/new/revoked.json" "$tmp/new/revoked.json.sig" --repo "$repo" --clobber
fi

gh release download revoked --repo "$repo" --dir "$tmp/again" --pattern revoked.json --pattern revoked.json.sig
verify "$tmp/again" && cmp -s "$tmp/again/revoked.json" "$tmp/new/revoked.json" ||
    die "what the release serves is not what was signed: run this again"
if [ "$state" = published ]; then
    echo "sign-revoked: serial $serial is live"
else
    echo "sign-revoked: serial $serial is on a DRAFT release; publish it by hand when ready"
fi
