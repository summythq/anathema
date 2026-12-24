#!/usr/bin/env bash
# Puts the online installers' live images, and the files that go with them, on a DRAFT installer release and lists them
# in SHA256SUMS, so sign-sums.sh signs them with everything else. They are built on a Linux machine, not by CI. This
# never signs and never publishes.
#
#   tools/release/add-image.sh installer-vX.Y.Z FILE...
#
# The files it takes, each with the version of the tag in its name:
#
#   anathema-online-installer-X.Y.Z-x86_64.img.zst         graphical installer, the one the flasher looks for
#                                                          (crates/anathema-flash, download.rs `image_name`)
#   anathema-online-installer-X.Y.Z-text-x86_64.img.zst    text installer
#   ...-x86_64.img.zip, ...-text-x86_64.img.zip            the same images for other USB writers
#   ...-licenses.tar[.zst], ...-text-licenses.tar[.zst]    licences and sources, published next to each image
set -euo pipefail

die() { echo "add-image: $*" >&2; exit 1; }

[ $# -ge 2 ] || die "usage: add-image.sh TAG FILE..."
tag=$1; shift
repo=${ANATHEMA_REPO:-summythq/anathema}
[[ $tag =~ ^installer-v([0-9]+\.[0-9]+\.[0-9]+)$ ]] || die "$tag is not an installer-vX.Y.Z tag"
stem=anathema-online-installer-${BASH_REMATCH[1]}
crates=$(cd -- "$(dirname -- "$0")/../.." && pwd)/THIRD_PARTY_CRATES.txt
# everything is checked before the release is touched
for file in "$@"; do
    name=$(basename "$file")
    case $name in
        "$stem-x86_64.img.zst" | "$stem-text-x86_64.img.zst") ;;
        "$stem-x86_64.img.zip" | "$stem-text-x86_64.img.zip") ;;
        "$stem-licenses.tar" | "$stem-licenses.tar.zst" | "$stem-text-licenses.tar" | "$stem-text-licenses.tar.zst") ;;
        *) die "$name is not a file of $tag (the names are at the top of this script)" ;;
    esac
    [ -f "$file" ] || die "no file $file"
    # a truncated file would be signed otherwise
    case $name in
        *.zst) if command -v zstd > /dev/null; then zstd -tq "$file" || die "$name is not a valid zstd file"; fi ;;
        *.zip) python3 -I -c 'import sys, zipfile; sys.exit(zipfile.ZipFile(sys.argv[1]).testzip() is not None)' "$file" 2> /dev/null || die "$name is not a valid zip file" ;;
        *.tar) tar -tf "$file" > /dev/null 2>&1 || die "$name is not a valid tar file" ;;
    esac
    # the archive that goes with an image has the licences of the Rust crates in it, as they are in this checkout
    case $name in *-licenses.tar | *-licenses.tar.zst)
        case $name in *.zst) unpack=(zstd -dcq) ;; *) unpack=(cat) ;; esac
        "${unpack[@]}" "$file" | python3 -I -c '
import sys, tarfile
want, found = open(sys.argv[1], "rb").read(), []
with tarfile.open(fileobj=sys.stdin.buffer, mode="r|") as t:
    for m in t:
        if m.isfile() and m.name.rsplit("/", 1)[-1] == "THIRD_PARTY_CRATES.txt":
            found.append(t.extractfile(m).read() == want)
sys.exit(not found or not all(found))' "$crates" || die "$name does not hold THIRD_PARTY_CRATES.txt as it is in this checkout" ;;
    esac
done
command -v gh > /dev/null || die "gh is not installed"
[ "$(gh release view "$tag" --repo "$repo" --json isDraft --jq .isDraft)" = true ] || die "$tag in $repo is not a draft release: not touching it"

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
gh release download "$tag" --repo "$repo" --pattern SHA256SUMS --dir "$tmp" || die "the draft has no SHA256SUMS yet (run the Installer release workflow first)"
for file in "$@"; do
    name=$(basename "$file")
    sum=$(shasum -a 256 "$file" | cut -d' ' -f1)
    awk -v name="$name" '$2 != name' "$tmp/SHA256SUMS" > "$tmp/new"
    echo "$sum  $name" >> "$tmp/new"
    mv "$tmp/new" "$tmp/SHA256SUMS"
    echo "add-image: $sum  $name"
done
# keep `version:` on line 1 if the file has it
if grep -q '^version:' "$tmp/SHA256SUMS"; then
    { grep '^version:' "$tmp/SHA256SUMS"; grep -v '^version:' "$tmp/SHA256SUMS"; } > "$tmp/new" && mv "$tmp/new" "$tmp/SHA256SUMS"
fi
# the signed file must not name a stale signature
gh release delete-asset "$tag" SHA256SUMS.sig --repo "$repo" --yes 2> /dev/null || true
gh release upload "$tag" "$@" "$tmp/SHA256SUMS" --repo "$repo" --clobber
echo "add-image: $# file(s) are on the draft $tag. Next: tools/release/sign-sums.sh $tag"
