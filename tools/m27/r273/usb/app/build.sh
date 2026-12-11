#!/bin/bash
# build.sh: build M27Installer.app (x86_64, ad-hoc signed) next to this script (or into $1).
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
out=${1:-$here}
app=$out/M27Installer.app
rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
clang -arch x86_64 -fobjc-arc -Wall -Wextra -Wno-unused-parameter -O1 -mmacosx-version-min=26.0 \
  -framework Cocoa -o "$app/Contents/MacOS/M27Installer" "$here/M27Installer.m"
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
file "$app/Contents/MacOS/M27Installer"
echo "built $app"
