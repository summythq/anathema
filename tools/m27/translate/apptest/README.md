# App test for arm64 app translation

Runs many real Mac apps, translated from arm64 to x86_64 by m27aot (Cranelift backend), in a test machine and
records what breaks, so translator, runtime and bridge gaps show up in bulk instead of one app at a time.
It sits beside the in-guest translation daemon (`crates/anathema-translate`, `tools/m27/translate/`, PR #197) and
uses the same m27aot command line; it does not replace the daemon.

Everything runs on Linux. No Apple tools, no Mac. Downloads, unpacked apps and translations stay in the lab folder
(`LAB`), never in the repository.

## Pieces

| file | does |
|---|---|
| `catalog.py` | builds `LAB/catalog.json` from Homebrew's public cask API: one `.app` from a GitHub release, no `.pkg`, no kext/system extension/driver/VPN, sizes by HEAD request, licences from the GitHub API; only open licences are tested |
| `prepare.py` | downloads one app (sha256 checked), unpacks it (bsdtar; 7-Zip for `.dmg`), lists every Mach-O (archs, role, encrypted, notable libraries), thins a universal app to its arm64 slices |
| `translate_host.py` | m27aot on the host for every arm64 file, with the daemon's options (`--backend cranelift --name --report --work`, `--ident` only when unsigned) |
| `runapp.py` | pushes the app to the machine (as a tar: `anthem push` drops symlinks), opens it as the logged-in user, probes at 15/30/60 s, sends Cmd+, after 30 s, screenshots, quits, collects crash reports, unified-log errors and the m27aot lines of the serial console; `--mode guest` translates inside the guest with the daemon instead |
| `guest/at.sh`, `guest/wins.js` | the guest half (root through adb): install, launch, probe (window list from CoreGraphics), quit, logs, clean |
| `classify.py` | outcome per app (skip, translate-fail, void, launch-fail, crash, exited, hung, no-ui, runs), failure signatures grouped across apps, `LAB/results.md` and `LAB/results.csv` |
| `labvm.sh` | the test machine up/down/reset under the shared VM slot script; QEMU at nice 0 |
| `batch.sh` | one app after another: prepare, translate, run, classify, clean up; resets the machine every 20 apps and after a guest panic |

## Setup

1. m27aot with the Cranelift feature (`cargo build --release --features cranelift` in `tools/m27/aot`), copied to
   `LAB/bin/m27aot`, its runtime beside it: `LAB/bin/m27aot --build-rt LAB/bin/rt` (with `M27AOT_LIBCXX_INC`, see
   `rt/sdkfree/fetch-libcxx.sh`). For `--mode guest`: `LAB/kit/` with `anathema-translated` (PR #197), the macOS
   m27aot (`cross/build-darwin.sh`) as `m27aot` and the same `rt/`.
2. A desktop test machine from a `--test-vm --test-autologin` build (adb as root, the user logged in): an Anthem
   machine whose stick is a reflinked copy of the build's stick. Its stick runs with `snapshot=on`, so a reset
   throws away whatever the apps did. Give it a blank second disk and format it once in the guest
   (`diskutil eraseDisk JHFS+ Scratch GPT disk0`): the harness works on `/Volumes/Scratch` (the system volume
   has little room).
3. `python3 catalog.py build LAB`, then `batch.sh $(python3 catalog.py next LAB 10)`.

Environment for `batch.sh`/`runapp.py`/`labvm.sh`: `LAB`, `M` (machine), `ANTHEM_WORK`, `ANTHEM_QEMU`, `VMSLOT`.

## Notes

- Universal apps are tested by thinning every Mach-O to its arm64 slice; `kind` in the results says which apps are
  arm64-only and which were thinned.
- A run during which the guest panicked or rebooted is `void` and retried once after a reset; it says nothing
  about the app.
- Crash details from the m27aot runtime (symbolized backtrace, exception, abort message) are switched on per app
  with `open --env M27AOT_CRASH_DETAIL=1`.
- **Test machine only:** before each app starts, `at.sh grant` allows Accessibility, Input Monitoring, PostEvent,
  Screen Recording and Automation (System Events, Finder) for its bundle id in the TCC databases; the rows are
  removed after the run. This is a deliberate relaxation of a privacy check for testing and must never reach
  tester images. Other prompts (local network, ...) are recorded and dismissed with the default (Escape).
- Menu bar status items are not placed on current images (known issue D6: no MenuBarAgent); an app whose only UI is
  such an item is `runs-menubar`, not a failure. Apps that exit 0 at once with no crash are `one-shot`.
- Mac App Store apps are not used: they are FairPlay encrypted and need an Apple ID.
