#!/bin/bash
# Rebuilds Sources/AnathemaUI/Resources/Fonts from the website's own font files.
#   fonts-from-site.sh /path/to/anathema-web/public/fonts
# Every source file is checked against the sha1 below and the script refuses on a mismatch.
# woff2 is only decompressed to a plain sfnt (fontTools woff2.decompress: no subsetting, no table or timestamp changes),
# in a throwaway venv.
set -euo pipefail
cd "$(dirname "$0")"

SRC="${1:?usage: fonts-from-site.sh PATH_TO_anathema-web/public/fonts}"
DEST="Sources/AnathemaUI/Resources/Fonts"

# source woff2, source sha1, resulting ttf
FONTS=(
  "garamond.woff2 5f1a1f1750099acd21d38c2294b6732191a767a9 EBGaramond.ttf"
  "garamond-greek.woff2 98223b77354550ab1d0ad19ef0b8410c3cae4663 EBGaramond-Greek.ttf"
  "pixelify.woff2 9734fd7ed1deb5c5d40fa25275a4c57954988045 PixelifySans-400.ttf"
  "pixelify-600.woff2 875a6b0911f6e299b6516ce0769033fca1996e02 PixelifySans-600.ttf"
  "martian-mono.woff2 136b23ee8e027b717cdbe67c30f3d07b20daed3b MartianMono.ttf"
)
# licence files copied unchanged
LICENCES=(
  "OFL-eb-garamond.txt 0a3a857a2c7a3eb645a7b65058f179ef7aee2922"
  "OFL-martian-mono.txt e0c203cbd00efdb72fb88ced7180ecc48092c9bb"
  "OFL-pixelify-sans.txt 7f5b0a03217c2eb73b728982595f7885e04e62c0"
)

sha1() { shasum -a 1 "$1" | cut -d' ' -f1; }

for row in "${FONTS[@]}" "${LICENCES[@]}"; do
  set -- $row
  [ -f "$SRC/$1" ] || { echo "missing $SRC/$1" >&2; exit 1; }
  [ "$(sha1 "$SRC/$1")" = "$2" ] || { echo "sha1 mismatch for $1 (got $(sha1 "$SRC/$1"), want $2)" >&2; exit 1; }
done

TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT
python3 -m venv "$TMP/venv"
"$TMP/venv/bin/pip" install -q fonttools brotli
cat > "$TMP/conv.py" <<'PY'
import sys
from fontTools.ttLib import woff2
woff2.decompress(sys.argv[1], sys.argv[2])
PY

mkdir -p "$DEST"
for row in "${FONTS[@]}"; do
  set -- $row
  "$TMP/venv/bin/python" "$TMP/conv.py" "$SRC/$1" "$DEST/$3"
done
for row in "${LICENCES[@]}"; do
  set -- $row
  cp "$SRC/$1" "$DEST/$1"
done
(cd "$DEST" && shasum -a 256 *.ttf > FONTS.sha256)
echo "wrote $DEST"; cat "$DEST/FONTS.sha256"
