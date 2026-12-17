# Anathema installer for macOS

A SwiftUI app that runs `anathema-core` and walks you through building and writing the install stick.
It follows `apps/shared/CONTRACT.md`. Needs macOS 14 or newer, runs on Intel and Apple silicon, no dependencies.

## Build and test

    swift build
    swift test
    xcodebuild -scheme Anathema -destination 'platform=macOS' -derivedDataPath /some/scratch clean build
    xcodebuild -scheme Anathema -destination 'platform=macOS' -derivedDataPath /some/scratch test

For a debug build, `ANATHEMA_CORE=/path/to/anathema-core` picks the core (for example `apps/shared/mock/anathema-core`).
A core picked this way is never run with administrator rights.

## Mock mode

    Anathema --mock                      # canned events, no subprocess, no disk access, never elevates
    ANATHEMA_MOCK_SCENARIO=build-error Anathema --mock
    Anathema --mock --snapshots DIR      # writes every screen as a 2x PNG, then quits

Scenarios: `ok`, `no-disks`, `bad-hardware`, `fetch-network`, `space`, `build-error`, `write-error`, `admin`.
`ANATHEMA_MOCK_SPEED` scales the delays (default 0.25, 0 is instant).

## Make the app

`crates/anathema-core` is not in this tree yet. Without a staged core the app still builds and runs with `--mock`; it cannot build a real image, and its Licenses screen shows the repo's `THIRD_PARTY.md`.

1. Build `anathema-core` yourself (this folder never runs cargo) and collect the assets folder
   (`BOOTX64.EFI`, `m27aot`, `rt/rt.manifest`, `Anathema*.kext`).
2. Stage them. The core and `m27aot` run natively on the Mac (arm64, x86_64 or universal). `m27aot` must have
   every arch the core has:

        ./bundle-core.sh --core path/to/anathema-core --assets path/to/assets
        ./bundle-core.sh --core core-x86_64 --core core-arm64 --assets path/to/assets   # joins them with lipo

3. Build the app. It lands in `build/Anathema.app`, ad-hoc signed:

        ./make-app.sh                    # the archs of the staged core
        ARCHS=x86_64 ./make-app.sh       # Intel only

The build step compiles with Apple's clang, so the Mac running the app needs the command line tools
(`xcode-select --install`). The app checks for them before the build.

The core and assets go to `Contents/Resources/anathema-core` and `Contents/Resources/assets`. The app passes
`--assets` to `build` when that folder exists. Release builds run only that bundled core.

## Where things go

- Cache: `~/Library/Caches/Anathema`. Output: `~/Library/Application Support/Anathema/out`.
- Only `write-stick` runs with administrator rights, through the macOS authorization prompt.
- The password goes to the core's stdin and nowhere else.

Fonts and licences: see `THIRD_PARTY.md`. To rebuild the bundled TTFs from the site's woff2 files, run `./fonts-from-site.sh`
(it checks the source hashes and rewrites `FONTS.sha256`).
