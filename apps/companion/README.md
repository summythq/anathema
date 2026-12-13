# Anathema companion

`Anathema.app` is the small app that ships on every Anathema install of macOS 27. It shows what this PC runs and how well each part is supported, checks for new versions, helps you report a problem, and links to the community. The plan is in `docs/companion-app.md`.

It is 100% Swift (SwiftUI and AppKit). No web views, no command line tools, no third party code. It shares the installer's code and look: `AnathemaKit` (hardware database, update checks, checks) and `AnathemaUI` (the brand kit) from `installers/macos`.

## Build

    xcodebuild -scheme AnathemaCompanion -destination 'platform=macOS,arch=x86_64' -derivedDataPath /tmp/companion test
    VERSION=1.2.3 ./make-app.sh        # build/Anathema.app, x86_64, ad hoc signed

The package targets macOS 13 in its manifest because Xcode's macOS 27 SDK drops x86_64 for a 27.0 target. `make-app.sh` sets `LSMinimumSystemVersion` to 27.0 in the app's Info.plist instead. `Resources/bundle.json` holds the app, loader, driver and core file versions (from optional `core.version`, `assets.version` and `loader.version` files in `stage/`).

## Privacy

- No telemetry: no analytics, crash reporter, identifier or cookie.
- The only network request the app makes by itself is the update check: one unauthenticated call to the GitHub Releases API on launch, and only while "Check for updates automatically" is on (it is on by default). GitHub sees the IP address.
- The hardware list is made on the Mac from the copy of the database inside the app. It is never downloaded or sent.
- The report buttons only open the browser on a prefilled page you can edit. Logs are only listed when you open "Attach logs", and they are only copied to a folder on your Desktop.
- A test scans the sources for web views, `Process(`, `system(`, `posix_spawn` and `/usr/bin/`, so the app stays native.

## Try it without a Mac like the target

    AnathemaCompanion --mock                        replay canned data and an update that is available
    AnathemaCompanion --mock-update=none|available|fail
    AnathemaCompanion --mock --snapshots DIR        write every screen as a 2x PNG

Mock mode never touches the network.
