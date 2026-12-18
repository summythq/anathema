#!/bin/bash
# Builds Anathema.app: release build, fonts and data copied in, ad-hoc signed.
#   ARCHS="x86_64 arm64"  architectures to build (default: those of the staged core, else both)
#   SCRATCH=DIR           SwiftPM build folder (default: .build)
#   OUT=DIR               where Anathema.app goes (default: build)
#   VERSION=1.2.3         the installer version, shown in the window and used for update checks (default: 0.1.0)
#   STAGE=DIR             output of bundle-core.sh (default: stage), copied into Contents/Resources if present
set -euo pipefail
cd "$(dirname "$0")"

SCRATCH="${SCRATCH:-.build}"
OUT="${OUT:-build}"
STAGE="${STAGE:-stage}"
VERSION="${VERSION:-0.1.0}"

# The app cannot run its core on an arch the core was not built for.
if [ -e "$STAGE/anathema-core" ]; then
  core_archs="$(lipo -archs "$STAGE/anathema-core")"
  ARCHS="${ARCHS:-$core_archs}"
  for a in $ARCHS; do
    case " $core_archs " in *" $a "*) ;; *) echo "the staged core has no $a slice (has: $core_archs)" >&2; exit 1 ;; esac
  done
fi
ARCHS="${ARCHS:-x86_64 arm64}"

archflags=()
for a in $ARCHS; do archflags+=(--arch "$a"); done

swift build -c release --scratch-path "$SCRATCH" "${archflags[@]}"
BIN="$(swift build -c release --scratch-path "$SCRATCH" "${archflags[@]}" --show-bin-path)"

APP="$OUT/Anathema.app"
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources/Fonts"
cp "$BIN/Anathema" "$APP/Contents/MacOS/Anathema"
cp Sources/AnathemaUI/Resources/Fonts/* "$APP/Contents/Resources/Fonts/"
mkdir -p "$APP/Contents/Resources/Art"
cp Sources/AnathemaUI/Resources/Art/*.json "$APP/Contents/Resources/Art/"
# The app icon is the mark from the shared art, drawn at whole pixels per cell.
ICONSET="$SCRATCH/AppIcon.iconset"
rm -rf "$ICONSET"
python3 make-icon.py "$ICONSET"
iconutil -c icns "$ICONSET" -o "$APP/Contents/Resources/AppIcon.icns"
cp Sources/AnathemaKit/Resources/compat.json "$APP/Contents/Resources/compat.json"

# The Licenses sheet: our licence, and the notices as the core in this app prints them (a source build's otherwise).
# The fonts' licences are already in Fonts/.
cp ../../LICENSE "$APP/Contents/Resources/LICENSE"
NOTICES="$APP/Contents/Resources/THIRD_PARTY.txt"
if [ -e "$STAGE/anathema-core" ]; then
  "$STAGE/anathema-core" licenses > "$NOTICES" || { echo "the staged core cannot print its licenses (too old?)" >&2; exit 1; }
  # The command line ends every run with a "done" event, which is not part of the notices.
  sed -i '' '/^{"event":"done"}$/d' "$NOTICES"
  # Only a core that has the LZVN port owes its notice.
  if [ -e ../../crates/anathema-media/src/lzvn_enc.rs ]; then
    grep -qF "Copyright (c) 2015-2016, Apple Inc." "$NOTICES" || { echo "the licenses lack the LZVN notice" >&2; exit 1; }
  fi
else
  # No core, so no core licenses: the repo's own notices stand in. Such an app cannot build anything.
  cp ../../THIRD_PARTY.md "$NOTICES"
fi

if [ -d "$STAGE" ]; then
  [ -e "$STAGE/anathema-core" ] && cp "$STAGE/anathema-core" "$APP/Contents/Resources/anathema-core"
  [ -d "$STAGE/assets" ] && cp -R "$STAGE/assets" "$APP/Contents/Resources/assets"
else
  echo "note: no $STAGE folder, so this app has no anathema-core (run bundle-core.sh first)" >&2
fi

# What this app was built with. Versions of the core and assets come from optional files in the stage folder.
core_version="unknown"; assets_version="unknown"
[ -s "$STAGE/core.version" ] && core_version="$(head -n 1 "$STAGE/core.version" | tr -d '"\\\r')"
[ -s "$STAGE/assets.version" ] && assets_version="$(head -n 1 "$STAGE/assets.version" | tr -d '"\\\r')"
printf '{"installer":"%s","core":"%s","assets":"%s"}\n' "$VERSION" "$core_version" "$assets_version" > "$APP/Contents/Resources/bundle.json"

cat > "$APP/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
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

# Ad-hoc signature: enough to run locally. Release signing and notarization come later.
[ -e "$APP/Contents/Resources/anathema-core" ] && codesign --force --sign - "$APP/Contents/Resources/anathema-core"
codesign --force --sign - "$APP"
codesign --verify --verbose=1 "$APP"
../check-licenses.sh "$APP"
echo "built $APP ($ARCHS)"
