# Anathema companion

`Anathema.app` is the small app that ships on every Anathema install of macOS 27. It shows what this PC runs and how well each part is supported, checks for new versions, helps you report a problem, and links to the community. The plan is in `docs/companion-app.md`.

It is 100% Swift (SwiftUI, with a little AppKit). No web views, no command line tools, no third party code. It shares the installer's code and look: `AnathemaKit` (hardware database, update checks, checks) and `AnathemaUI` (the brand kit) from `installers/macos`.

## Build

It is a real macOS 27 app: Swift 6, SwiftUI with Observation, arm64, deployment target 27.0. On a PC it is translated to x86_64 by m27aot like every other binary on the image (see `docs/companion-app.md`).

    xcodebuild -project Anathema.xcodeproj -scheme Anathema -destination 'platform=macOS,arch=arm64' -derivedDataPath /tmp/companion test
    VERSION=1.2.3 ./make-app.sh        # build/Anathema.app, arm64 only, minos 27.0, ad hoc signed
    swift test                         # the same tests through the Swift package, handy without Xcode

`Anathema.xcodeproj` is written by `python3 generate-xcodeproj.py` (no third party tools). Run it again after adding or removing a source file, and commit the result. The app depends on `AnathemaKit` and `AnathemaUI` from `installers/macos` by path; their resource bundles (hardware database, limits, fonts) are copied into the app by Xcode. `Package.swift` only exists for `swift test`. `Resources/bundle.json` holds the app, loader, driver and core file versions (from optional `core.version`, `assets.version` and `loader.version` files in `stage/`).

## Code rules

- Observation only: `@Observable` models, `@State`, `@Bindable`, `@Environment`. A test rejects `ObservableObject`, `@Published`, `@StateObject`, `@ObservedObject` and `@EnvironmentObject`.
- Swift 6 language mode with complete concurrency checking. The registry and sysctl reads run off the main actor.
- AppKit only where SwiftUI cannot: `NSWorkspace` to show a folder in Finder, `NSApplicationDelegateAdaptor` to quit when the last window closes, and `NSApplication.shared` for the snapshot renderer.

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
