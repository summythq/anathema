# Anathema companion

`Anathema.app` shows what is in the PC and what works on it, installs signed updates and helps you report a problem. The [companion guide](../../docs/companion-app.md#how-it-gets-into-the-image) explains which images include it.

The interface is SwiftUI. `Engine/` reads the PC and checks and installs updates, with `AnathemaKit` from `installers/macos` by path. The [privileged update helper](../../crates/anathema-update/) is written in Rust.

The Drivers page is switched off (`RealSource.driversOffered`).

## Build

A macOS 27 app: Swift 6, arm64. On a PC it is translated to x86_64 by m27aot when Anathema is installed.

    VERSION=1.2.3 ./make-app.sh        # build/Anathema.app with the update helper and the driver manager
    ./make-app.sh --no-helper          # the app alone, for working on the UI
    swift test --package-path Engine
    xcodebuild test -project Anathema.xcodeproj -scheme Tests -destination 'platform=macOS,arch=arm64'

The version in the Xcode project is the app's. It is `SYSTEM_VERSION` of `anathema-rootapply`, or one patch ahead for an update of the app alone. `make-app.sh` builds with `SYSTEM_VERSION` unless `VERSION` is set, so an app update is built with its version there.

## Updates

The app looks for `app-vX.Y.Z` releases (itself) and `system-update-vX.Y.Z` releases (the system), checks the Ed25519 signature, every file's size and SHA-256 and the signed list of withdrawn updates, and hands them to the root helper. See [App self-update](../../docs/companion-app.md#app-self-update).

`defaults write net.summyt.anathema UpdateFeedURL http://HOST:PORT/releases.json` points it at a test feed. Signatures are still checked.
