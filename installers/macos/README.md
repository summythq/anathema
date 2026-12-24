# Anathema USB installer for macOS

A SwiftUI app that puts the Anathema online installer (a live image of about 150 MB) on a USB drive. It follows
`apps/shared/FLASHER.md` for behaviour and `apps/shared/DESIGN.md` for looks and words. Needs macOS 14 or newer, runs
on Intel and Apple silicon, no dependencies.

The app does no downloading, checking or writing itself. It runs `anathema-flash` (`crates/anathema-flash`) as a
child process and shows its events: `fetch` (download and verify the signed image), `disks`, and `write`, which is the
only step that needs the administrator password. The helper stays the person's own process and runs with `--authopen`:
macOS's `/usr/libexec/authopen` asks for the password and hands it the open drive. A root shell of `osascript` does not
work, because macOS's privacy control then refuses the drive ("Operation not permitted").

The Choose drive screen has "Also put macOS on this drive", off by default and shown only when
`anathema-flash macos-info` says the copy is available. The copy is downloaded (`fetch --macos`) when a drive is chosen
with the box ticked, and passed to `write` as `--macos PATH`.

The helper is found at `Contents/MacOS/anathema-flash` next to the app, then `Contents/Helpers/anathema-flash`, then
the path in `ANATHEMA_FLASH`.

## Build and test

    swift build
    swift test

The tests run the real `anathema-flash` against a fake drive (a plain file) with a throwaway signing key. They use
`ANATHEMA_FLASH` or `target/debug/anathema-flash` in this repository (`cargo build -p anathema-flash`), and skip with a
message when neither exists.

## Make the app

Build `anathema-flash` yourself (this folder never runs cargo), then:

    ./make-app.sh --flash path/to/anathema-flash       # the archs of the helper
    ARCHS=x86_64 ./make-app.sh --flash path/to/anathema-flash

`build/Anathema.app` is ad-hoc signed, with the helper at `Contents/MacOS/anathema-flash` (also signed). Join an
Intel and an Apple silicon helper with `lipo -create` first for a universal app.

## Test hooks and auto mode

A debug `anathema-flash` has hooks (release builds ignore them). `ANATHEMA_FLASH_FAKE_DISK=/path/file` makes the one
drive a plain file and the app then skips the administrator prompt. `ANATHEMA_FLASH_AUTORUN=1` runs the whole flow with
no window and no clicks (first drive, its confirmation typed, written), prints the next steps and exits 0 at Done or 1 on any
failure:

    ANATHEMA_FLASH_AUTORUN=1 ANATHEMA_FLASH_TEST_KEY=KEY ANATHEMA_FLASH_FAKE_DISK=/tmp/drive.img \
      ANATHEMA_FLASH_BASE=DIR ANATHEMA_FLASH_VERSION=0.0.1 build/Anathema.app/Contents/MacOS/Anathema

`anathema-flash test-release --out DIR --version 0.0.1 --mb 8` makes a release and prints `test_key`.

## Where things go

- Download cache: `~/Library/Caches/Anathema/flash`, passed to `fetch` explicitly.
- Only `write` runs with administrator rights, through the macOS password prompt.

Fonts and licences: see `THIRD_PARTY.md`. To rebuild the bundled TTFs from the site's woff2 files, run `./fonts-from-site.sh`
(it checks the source hashes and rewrites `FONTS.sha256`).
