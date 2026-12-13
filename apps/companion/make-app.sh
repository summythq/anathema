#!/bin/bash
# Builds Anathema.app, the companion that ships on every Anathema install: release build, fonts and data copied in, ad hoc signed.
#   VERSION=1.2.3   the app's version (default 0.1.0)
#   ARCHS="x86_64"  architectures to build (default: x86_64, the PC's side)
#   SCRATCH=DIR     SwiftPM build folder (default: .build)
#   OUT=DIR         where Anathema.app goes (default: build)
#   STAGE=DIR       optional folder with core.version, assets.version, loader.version (one line each) for bundle.json
# SwiftPM keeps the manifest's deployment target at macOS 13, because Xcode's macOS 27 SDK drops x86_64 for a 27.0 target.
# The app is limited to macOS 27 and later through LSMinimumSystemVersion in its Info.plist instead.
set -euo pipefail
cd "$(dirname "$0")"

ARCHS="${ARCHS:-x86_64}"
SCRATCH="${SCRATCH:-.build}"
OUT="${OUT:-build}"
STAGE="${STAGE:-stage}"
VERSION="${VERSION:-0.1.0}"
INSTALLER="../../installers/macos"

archflags=()
for a in $ARCHS; do archflags+=(--arch "$a"); done

swift build -c release --scratch-path "$SCRATCH" "${archflags[@]}"
BIN="$(swift build -c release --scratch-path "$SCRATCH" "${archflags[@]}" --show-bin-path)"

APP="$OUT/Anathema.app"
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources/Fonts"
cp "$BIN/AnathemaCompanion" "$APP/Contents/MacOS/Anathema"
cp "$INSTALLER"/Sources/AnathemaUI/Resources/Fonts/* "$APP/Contents/Resources/Fonts/"
cp "$INSTALLER/Sources/AnathemaKit/Resources/compat.json" "$APP/Contents/Resources/compat.json"

# What this app was built with, in the same shape as the installer's bundle.json.
read_version() { if [ -s "$STAGE/$1" ]; then head -n 1 "$STAGE/$1" | tr -d '"\\\r'; else echo unknown; fi; }
printf '{"installer":"%s","core":"%s","assets":"%s","loader":"%s"}\n' \
  "$VERSION" "$(read_version core.version)" "$(read_version assets.version)" "$(read_version loader.version)" \
  > "$APP/Contents/Resources/bundle.json"

cat > "$APP/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleIdentifier</key><string>net.summyt.anathema</string>
  <key>CFBundleName</key><string>Anathema</string>
  <key>CFBundleDisplayName</key><string>Anathema</string>
  <key>CFBundleExecutable</key><string>Anathema</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$VERSION</string>
  <key>CFBundleVersion</key><string>$VERSION</string>
  <key>LSMinimumSystemVersion</key><string>27.0</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>NSPrincipalClass</key><string>NSApplication</string>
</dict>
</plist>
PLIST

# Ad hoc signature: enough to run locally. Release signing comes later.
codesign --force --sign - "$APP"
codesign --verify --verbose=1 "$APP"
echo "built $APP ($ARCHS)"
