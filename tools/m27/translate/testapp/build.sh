#!/bin/bash
# Builds RRTest.app, an arm64-only AppKit app with one library in Frameworks. usage: build.sh OUTDIR
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
app=${1:?usage: build.sh OUTDIR}/RRTest.app
rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Frameworks"
mod=$(mktemp -d)
trap 'rm -rf "$mod"' EXIT
sw=(xcrun swiftc -O -swift-version 5 -target arm64-apple-macos27.0)
"${sw[@]}" -emit-library -emit-module -module-name Greet -emit-module-path "$mod/Greet.swiftmodule" \
  -Xlinker -install_name -Xlinker @rpath/libGreet.dylib -o "$app/Contents/Frameworks/libGreet.dylib" "$here/greet.swift"
"${sw[@]}" -I "$mod" -L "$app/Contents/Frameworks" -lGreet -Xlinker -rpath -Xlinker @executable_path/../Frameworks \
  -o "$app/Contents/MacOS/RRTest" "$here/main.swift"
cat > "$app/Contents/Info.plist" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
<key>CFBundleExecutable</key><string>RRTest</string>
<key>CFBundleIdentifier</key><string>net.summyt.anathema.rrtest</string>
<key>CFBundleName</key><string>RRTest</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleShortVersionString</key><string>1.0</string>
<key>LSMinimumSystemVersion</key><string>27.0</string>
<key>NSPrincipalClass</key><string>NSApplication</string>
</dict></plist>
PLIST
codesign -s - -f "$app/Contents/Frameworks/libGreet.dylib"
codesign -s - -f "$app"
