#!/bin/bash
# build.sh: build M27Installer.app (ad-hoc signed) next to this script (or into $1).
#   ARCHS=arm64    (default) what the stick carries: anathema-core translates it to x86_64 with m27aot
#   ARCHS=x86_64   runs as it is, for fix-usb/, which puts the app on a stick without the core
#   SCRATCH=DIR    SwiftPM build folder (default: .build)
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
out=${1:-$here}
ARCHS=${ARCHS:-arm64}
SCRATCH=${SCRATCH:-$here/.build}
app=$out/M27Installer.app
ui=$here/../../../../../installers/macos/Sources/AnathemaUI/Resources

swift build -c release --package-path "$here" --scratch-path "$SCRATCH" --arch "$ARCHS"
bin=$(swift build -c release --package-path "$here" --scratch-path "$SCRATCH" --arch "$ARCHS" --show-bin-path)

rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources/Fonts" "$app/Contents/Resources/Art"
cp "$bin/M27Installer" "$app/Contents/MacOS/M27Installer"
cp "$ui"/Fonts/* "$app/Contents/Resources/Fonts/"
cp "$ui"/Art/*.json "$app/Contents/Resources/Art/"
cat >"$app/Contents/Info.plist" <<'PL'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>CFBundleExecutable</key><string>M27Installer</string>
	<key>CFBundleIdentifier</key><string>net.summyt.anathema.m27installer</string>
	<key>CFBundleName</key><string>M27 Installer</string>
	<key>CFBundleDisplayName</key><string>Install macOS 27</string>
	<key>CFBundlePackageType</key><string>APPL</string>
	<key>CFBundleShortVersionString</key><string>0.1</string>
	<key>CFBundleVersion</key><string>1</string>
	<key>LSMinimumSystemVersion</key><string>26.0</string>
	<key>NSPrincipalClass</key><string>NSApplication</string>
	<key>NSHighResolutionCapable</key><true/>
</dict>
</plist>
PL
codesign --force -s - "$app" >/dev/null 2>&1
[ "$(lipo -archs "$app/Contents/MacOS/M27Installer")" = "$ARCHS" ] || { echo "not $ARCHS" >&2; exit 1; }
file "$app/Contents/MacOS/M27Installer"
echo "built $app"
