#!/bin/bash
# Builds Anathema.app, the companion that ships on every Anathema install: a real macOS 27 app, arm64 only,
# built with Xcode from Anathema.xcodeproj, ad hoc signed.
#   VERSION=1.2.3   the app's version (default: the system's, SYSTEM_VERSION in anathema-rootapply)
#   SCRATCH=DIR     Xcode derived data folder (default: .build)
#   OUT=DIR         where Anathema.app goes (default: build)
#   STAGE=DIR       optional folder with core.version, assets.version, loader.version (one line each) for bundle.json
#   HELPER_BIN=FILE the root update helper (default: ../../target/aarch64-apple-darwin/release/anathema-update-helper)
#   --no-helper     skip the helper, for working on the UI only: installing updates then cannot work
# On a PC the app arrives translated to x86_64 by m27aot (see docs/companion-app.md), so only arm64 is built here.
set -euo pipefail
cd "$(dirname "$0")"

WITH_HELPER=1
for arg in "$@"; do
  case "$arg" in
    --no-helper) WITH_HELPER=0 ;;
    *) echo "unknown option: $arg" >&2; exit 2 ;;
  esac
done
HELPER_BIN="${HELPER_BIN:-../../target/aarch64-apple-darwin/release/anathema-update-helper}"
if [ "$WITH_HELPER" = 1 ] && [ ! -f "$HELPER_BIN" ]; then
  echo "the update helper is missing: $HELPER_BIN" >&2
  echo "build it with: cargo build --release --target aarch64-apple-darwin -p anathema-update  (or set HELPER_BIN, or pass --no-helper for UI work)" >&2
  exit 1
fi

SCRATCH="${SCRATCH:-.build}"
OUT="${OUT:-build}"
STAGE="${STAGE:-stage}"
VERSION="${VERSION:-$(sed -n 's/^pub const SYSTEM_VERSION: &str = "\(.*\)";$/\1/p' ../../crates/anathema-rootapply/src/lib.rs)}"
[ -n "$VERSION" ] || { echo "no SYSTEM_VERSION in anathema-rootapply" >&2; exit 1; }

xcodebuild -project Anathema.xcodeproj -scheme Anathema -configuration Release \
  -destination 'generic/platform=macOS' ARCHS=arm64 ONLY_ACTIVE_ARCH=NO \
  MARKETING_VERSION="$VERSION" CURRENT_PROJECT_VERSION="$VERSION" \
  -derivedDataPath "$SCRATCH" build | tail -n 3

BUILT="$SCRATCH/Build/Products/Release/Anathema.app"
APP="$OUT/Anathema.app"
rm -rf "$APP"
mkdir -p "$OUT"
cp -R "$BUILT" "$APP"

# The root helper and the launchd job that starts it. SMAppService registers the job when the first update is installed.
if [ "$WITH_HELPER" = 1 ]; then
  cp "$HELPER_BIN" "$APP/Contents/MacOS/anathema-update-helper"
  chmod 755 "$APP/Contents/MacOS/anathema-update-helper"
  mkdir -p "$APP/Contents/Library/LaunchDaemons"
  cp LaunchDaemons/net.summyt.anathema.updater.plist "$APP/Contents/Library/LaunchDaemons/"
fi

# What this app was built with, in the same shape as the installer's bundle.json.
read_version() { if [ -s "$STAGE/$1" ]; then head -n 1 "$STAGE/$1" | tr -d '"\\\r'; else echo unknown; fi; }
printf '{"installer":"%s","core":"%s","assets":"%s","loader":"%s"}\n' \
  "$VERSION" "$(read_version core.version)" "$(read_version assets.version)" "$(read_version loader.version)" \
  > "$APP/Contents/Resources/bundle.json"

# Ad hoc signature: enough to run locally. Release signing comes later.
if [ "$WITH_HELPER" = 1 ]; then codesign --force --sign - "$APP/Contents/MacOS/anathema-update-helper"; fi
codesign --force --sign - "$APP"
codesign --verify --verbose=1 "$APP"

# It must be a 27.0 arm64 binary and nothing else.
BIN="$APP/Contents/MacOS/Anathema"
[ "$(lipo -archs "$BIN")" = "arm64" ] || { echo "not arm64 only: $(lipo -archs "$BIN")" >&2; exit 1; }
minos="$(vtool -show-build "$BIN" | awk '/minos/ {print $2; exit}')"
[ "$minos" = "27.0" ] || { echo "minos is $minos, expected 27.0" >&2; exit 1; }
echo "built $APP (arm64, minos $minos)"
