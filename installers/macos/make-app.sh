#!/bin/bash
# Builds Anathema.app: release build, fonts and licences copied in, the anathema-flash helper bundled, ad-hoc signed.
#   ./make-app.sh --flash PATH    the anathema-flash binary to put in the app (a Mach-O file; required)
#   ARCHS="x86_64 arm64"  architectures to build (default: those of the helper)
#   SCRATCH=DIR           SwiftPM build folder (default: .build)
#   OUT=DIR               where Anathema.app goes (default: build)
#   VERSION=1.2.3         the installer version, shown in the window (default: 0.1.2)
set -euo pipefail
cd "$(dirname "$0")"

SCRATCH="${SCRATCH:-.build}"
OUT="${OUT:-build}"
VERSION="${VERSION:-0.1.2}"
FLASH=""
while [ $# -gt 0 ]; do
  case "$1" in
    --flash) FLASH="${2:?--flash needs a path}"; shift 2 ;;
    --flash=*) FLASH="${1#--flash=}"; shift ;;
    *) echo "usage: $0 --flash PATH-TO-anathema-flash" >&2; exit 2 ;;
  esac
done
[ -n "$FLASH" ] || { echo "usage: $0 --flash PATH-TO-anathema-flash" >&2; exit 2; }
[ -f "$FLASH" ] || { echo "no such file: $FLASH" >&2; exit 1; }
file -b "$FLASH" | grep -q "Mach-O" || { echo "$FLASH is not a Mach-O binary" >&2; exit 1; }

# The app cannot run its helper on an arch the helper was not built for.
flash_archs="$(lipo -archs "$FLASH")"
ARCHS="${ARCHS:-$flash_archs}"
for a in $ARCHS; do
  case " $flash_archs " in *" $a "*) ;; *) echo "the helper has no $a slice (has: $flash_archs)" >&2; exit 1 ;; esac
done

archflags=()
for a in $ARCHS; do archflags+=(--arch "$a"); done

swift build -c release --scratch-path "$SCRATCH" "${archflags[@]}"
BIN="$(swift build -c release --scratch-path "$SCRATCH" "${archflags[@]}" --show-bin-path)"

APP="$OUT/Anathema.app"
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources/Fonts"
cp "$BIN/Anathema" "$APP/Contents/MacOS/Anathema"
# the linker's debug notes name the folders it was built in, which a download must not show
strip -S "$APP/Contents/MacOS/Anathema"
cp "$FLASH" "$APP/Contents/MacOS/anathema-flash"
chmod 755 "$APP/Contents/MacOS/anathema-flash"
# Rust keeps source paths in the binary, and only the build of the helper can leave them out
if [ -z "${CI:-}" ] && LC_ALL=C grep -qF "$HOME/" "$APP/Contents/MacOS/anathema-flash"; then
  echo "warning: the helper names $HOME. Do not release it: build it with RUSTFLAGS=\"--remap-path-prefix=$HOME=/build\"" >&2
fi
cp Sources/AnathemaUI/Resources/Fonts/* "$APP/Contents/Resources/Fonts/"
mkdir -p "$APP/Contents/Resources/Art"
cp Sources/AnathemaUI/Resources/Art/*.json "$APP/Contents/Resources/Art/"
# The app icon is the mark from the shared art, drawn at whole pixels per cell.
ICONSET="$SCRATCH/AppIcon.iconset"
rm -rf "$ICONSET"
python3 make-icon.py "$ICONSET"
iconutil -c icns "$ICONSET" -o "$APP/Contents/Resources/AppIcon.icns"

# The Licenses sheet: our licence and the repo's third party notices. The fonts' licences are already in Fonts/.
cp ../../LICENSE "$APP/Contents/Resources/LICENSE"
cp ../../THIRD_PARTY.md "$APP/Contents/Resources/THIRD_PARTY.txt"
# the crates in anathema-flash
cp ../../THIRD_PARTY_CRATES.txt "$APP/Contents/Resources/"

cat > "$APP/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>NSRemovableVolumesUsageDescription</key><string>Anathema looks at your USB drives so that you can choose the one to erase.</string>
    <key>CFBundleIdentifier</key><string>net.summyt.anathema.installer</string>
  <key>CFBundleName</key><string>Anathema</string>
  <key>CFBundleDisplayName</key><string>Anathema</string>
  <key>CFBundleIconFile</key><string>AppIcon</string>
  <key>CFBundleExecutable</key><string>Anathema</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$VERSION</string>
  <key>CFBundleVersion</key><string>$VERSION</string>
  <key>LSMinimumSystemVersion</key><string>14.0</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>NSPrincipalClass</key><string>NSApplication</string>
</dict>
</plist>
PLIST

# Ad-hoc signature: enough to run locally. Release signing and notarization come later. The helper first.
codesign --force --sign - "$APP/Contents/MacOS/anathema-flash"
codesign --force --sign - "$APP"
codesign --verify --verbose=1 "$APP"
../check-licenses.sh "$APP"
echo "built $APP ($ARCHS)"
