# Anathema companion

`Anathema.app` shows hardware and build details and what works on the PC, lists common problems, installs signed system updates and helps you report problems with a cleaned hardware report and log zip. The [companion guide](../../docs/companion-app.md#how-it-gets-into-the-image) explains which images include it.

The interface uses SwiftUI and AppKit. It shares AnathemaKit and AnathemaUI with the macOS installer. The [privileged update helper](../../crates/anathema-update/) is written in Rust.

## Build

It is a real macOS 27 app: Swift 6, SwiftUI with Observation, arm64, deployment target 27.0. On a PC it is translated to x86_64 by m27aot like every other binary on the image (see `docs/companion-app.md`).

    xcodebuild -project Anathema.xcodeproj -scheme Anathema -destination 'platform=macOS,arch=arm64' -derivedDataPath /tmp/companion test
    VERSION=1.2.3 ./make-app.sh        # build/Anathema.app, arm64 only, minos 27.0, ad hoc signed, with the update helper
    ./make-app.sh --no-helper          # the same without the helper, for working on the UI (installing updates then cannot work)
    swift test                         # the same tests through the Swift package, handy without Xcode

`Anathema.xcodeproj` is written by `python3 generate-xcodeproj.py` (no third party tools). Run it again after adding or removing a source file, and commit the result. The app depends on `AnathemaKit` and `AnathemaUI` from `installers/macos` by path; their resource bundles (hardware database, limits, fonts) are copied into the app by Xcode. `Package.swift` only exists for `swift test`. `Resources/bundle.json` holds the app, loader, driver and core file versions (from optional `core.version`, `assets.version` and `loader.version` files in `stage/`).

## Updates

The Updates screen downloads, verifies and installs signed system updates:

1. Check: one call to the GitHub Releases API (tags `system-vX.Y.Z`), then `manifest.json` and `manifest.json.sig` of the newest release, for the size and notes.
2. Install update: registers the daemon (`SMAppService`, once, only on a system without the preinstalled one; it runs `/Library/Anathema/anathema-update-helper`, which has to be there already), downloads the files into `~/Library/Caches/Anathema/updates/<version>/`, checks the Ed25519 signature on the manifest (project key embedded in `AnathemaKit`) and every file's size and sha256, then writes a request into `/Library/Anathema/Updates/requests/`.
3. The root helper (`anathema-update-helper`, copied into the app by `make-app.sh` from `HELPER_BIN`) re-verifies and installs. The app polls `/Library/Anathema/Updates/status.json` for progress. Then Restart now (a native restart Apple event).
4. Undo last update shows whenever `/Library/Anathema/install.json` has a `previous` set.

`defaults write net.summyt.anathema UpdateFeedURL http://HOST:PORT/releases.json` points the check at a local feed with the same JSON shape (the app allows local network http). Trust comes from the signature, never the transport. `This Mac` reads `install.json` when it exists and falls back to `Resources/bundle.json`. The logic lives in `installers/macos/Sources/AnathemaKit/SystemUpdate.swift`; the model and states in `Model.swift`.

The app also updates itself from `app-vX.Y.Z` releases, see [App self-update](../../docs/companion-app.md#app-self-update). The model is in `AppUpdate.swift`.

## Mac identity

Off by default. The page takes the model, serial number, board serial number, hardware UUID and ROM of a Mac the person owns, pasted as one text (`MacIdentity.parse`) or typed. It checks the form only, makes nothing up and asks no server. After the warning and the tick, the helper's `set-identity` writes `anathema/xidentity` to the boot partition, and the loader (`crates/anathema-xboot/src/identity.rs`) uses it from the next start on. `clear-identity` overwrites and removes it. The helper answers in `/Library/Anathema/Updates/identity.json`, which holds no value. No value goes into a log or a report (`IdentityTests`).

## Code rules

- Observation only: `@Observable` models, `@State`, `@Bindable`, `@Environment`. A test rejects `ObservableObject`, `@Published`, `@StateObject`, `@ObservedObject` and `@EnvironmentObject`.
- Swift 6 language mode with complete concurrency checking. The registry and sysctl reads run off the main actor.
- AppKit only where SwiftUI cannot: `NSWorkspace` to show a folder in Finder, `NSApplicationDelegateAdaptor` to quit when the last window closes (not while an update is running), and `NSApplication.shared` for the snapshot renderer.

## Privacy

- No telemetry: no analytics, crash reporter, identifier or cookie.
- The only network requests the app makes by itself are the update check: two unauthenticated calls to the GitHub Releases API on launch (system and app) plus the two small manifest files of a newer release, and only while "Check for updates automatically" is on (it is on by default). GitHub sees the IP address. The update files themselves are downloaded only when the user presses Install update.
- The hardware list is made on the Mac from the copy of the database inside the app. It is never downloaded or sent.
- The report buttons only open the browser on a prefilled page you can edit. The hardware report and the logs are only copied or saved on your PC, after personal values are taken out.
- A test scans the sources for web views, `Process(`, `system(`, `posix_spawn` and `/usr/bin/`, so the app stays native.

## Try it without a Mac like the target

    AnathemaCompanion --mock                        replay canned data and an update that is available
    AnathemaCompanion --mock-update=none|available|fail|installing|installed|failed|undo
    AnathemaCompanion --mock --snapshots DIR        write every screen as a 2x PNG

Mock mode never touches the network. It signs a small release with a key made on the spot and runs the real download, verify and request code against a pretend helper, so Install update can be clicked through.
