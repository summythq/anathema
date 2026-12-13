#!/bin/bash
# Builds Anathema.app: release build, fonts and data copied in, ad-hoc signed.
#   ARCHS="x86_64 arm64"  architectures to build (default: both, a universal app)
#   SCRATCH=DIR           SwiftPM build folder (default: .build)
#   OUT=DIR               where Anathema.app goes (default: build)
#   STAGE=DIR             output of bundle-core.sh (default: stage), copied into Contents/Resources if present
set -euo pipefail
cd "$(dirname "$0")"

ARCHS="${ARCHS:-x86_64 arm64}"
SCRATCH="${SCRATCH:-.build}"
OUT="${OUT:-build}"
STAGE="${STAGE:-stage}"
VERSION="${VERSION:-0.1.0}"

archflags=()
for a in $ARCHS; do archflags+=(--arch "$a"); done

swift build -c release --scratch-path "$SCRATCH" "${archflags[@]}"
BIN="$(swift build -c release --scratch-path "$SCRATCH" "${archflags[@]}" --show-bin-path)"

APP="$OUT/Anathema.app"
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources/Fonts"
cp "$BIN/Anathema" "$APP/Contents/MacOS/Anathema"
cp Sources/Anathema/Resources/Fonts/* "$APP/Contents/Resources/Fonts/"
cp Sources/AnathemaKit/Resources/compat.json "$APP/Contents/Resources/compat.json"

if [ -d "$STAGE" ]; then
  [ -e "$STAGE/anathema-core" ] && cp "$STAGE/anathema-core" "$APP/Contents/Resources/anathema-core"
  [ -d "$STAGE/assets" ] && cp -R "$STAGE/assets" "$APP/Contents/Resources/assets"
else
  echo "note: no $STAGE folder, so this app has no anathema-core (run bundle-core.sh first)" >&2
fi

cat > "$APP/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleIdentifier</key><string>net.summyt.anathema.installer</string>
  <key>CFBundleName</key><string>Anathema</string>
  <key>CFBundleDisplayName</key><string>Anathema</string>
  <key>CFBundleExecutable</key><string>Anathema</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$VERSION</string>
  <key>CFBundleVersion</key><string>$VERSION</string>
  <key>LSMinimumSystemVersion</key><string>13.0</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>NSPrincipalClass</key><string>NSApplication</string>
</dict>
</plist>
PLIST

# Ad-hoc signature: enough to run locally. Release signing and notarization come later.
[ -e "$APP/Contents/Resources/anathema-core" ] && codesign --force --sign - "$APP/Contents/Resources/anathema-core"
codesign --force --sign - "$APP"
codesign --verify --verbose=1 "$APP"
echo "built $APP ($ARCHS)"
