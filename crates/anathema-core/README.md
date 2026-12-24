# anathema-core

The one binary every installer front end drives. The contract is `docs/installer-spec.md`.

```
anathema-core check
anathema-core disks
anathema-core fetch --accept-license [--cache DIR]
anathema-core build --cache DIR --out DIR --password-stdin [--assets DIR] [--source PKG|URL] [--aot all|minimal|none] [--aot-from DIR]
                    [--jobs N] [--size BYTES] [--user NAME]
anathema-core write-stick --disk image:PATH --confirm image:PATH --out DIR
anathema-core report [--out DIR] [--esp MOUNTPOINT] [--zip FILE]
```

`write-stick` takes `--out` (the `build` output) and makes a stick image file. It refuses drives: it would know one only
by its name, which another drive can take over. `anathema-flash write` puts an image on a USB drive and checks on the open
drive that it is the one that was picked.

## Output

stdout is JSON lines only. Free text (the linker, the extractor) goes to stderr. Exit code 0 is success, 3 means the
license has not been accepted, 1 anything else.

| event | fields |
| --- | --- |
| `step` | `id`, `title` |
| `progress` | `done`, `total`, `unit` |
| `log` | `level`, `text` |
| `warn` | `text` |
| `error` | `code`, `text`, `hint` |
| `done` | |
| `check` | `item`, `name`, `status` (`supported`, `partial`, `unsupported`, `unknown`), `detail` |
| `limitation` | `text` |
| `disk` | `id`, `model`, `size`, `bus`, `removable`, `system`, `partitions`, `volumes` |
| `license` | `sha256`, `text` |
| `fetched` | `path`, `build` |
| `built` | `out`, `user` |
| `report` | `path`, `files` |

Error codes: `license`, `fetch`, `assets`, `space`, `platform`, `args`, `confirm`, `disk`, `use-flasher`,
`failed`.

## Assets

`build` needs a folder next to the program (or `--assets`) that the installer ships. None of it is Apple's:

| file | made by |
| --- | --- |
| `BOOTX64.EFI` | `cargo build --release --target x86_64-unknown-uefi -p anathema-xboot` |
| `AnathemaAccel.kext/` | `tools/m27/kext/AnathemaAccel/build.sh`, once per source change, on a Mac |
| `AnathemaAMFI.kext/` | `tools/m27/kext/AnathemaAMFI/build.sh`, on a Mac (it relaxes a security check, see its `policy.c`) |
| `AnathemaSandbox.kext/` | `tools/m27/kext/AnathemaSandbox/build.sh` (on Linux through `tools/m27/kext/portable/build.sh`): the Sandbox policy, so Apple's Quarantine.kext loads |
| `M27Installer.app/` | `tools/m27/r273/usb/app/build.sh <assets>`, on macOS only (the CI job `runtime objects` builds and uploads it): the disk installer every stick carries |
| `Anathema.app/` | `apps/companion/make-app.sh` with its update helper, from the main branch, on macOS with Xcode 27 (the CI jobs `runtime objects` and `native same image` build it at a pinned commit): the arm64 companion app; the `aot` step translates it |
| `m27aot` | `cargo build --release` in `tools/m27/aot` |
| `rt/` | `tools/m27/rt-manifest.sh rt`, on macOS only (the CI job `runtime objects` builds and uploads it) |

`build` refuses an `rt/` without a valid `rt.manifest` (format, `built macos-sdk`, pinned commit, checksums of the six files): the same sources built on Linux without the Apple SDK produced a system that never got past launchd's early boot. `--allow-dev-rt` only downgrades that to a warning for development builds. Never build the runtime on the user's machine.

`build` also needs `clang` 17 or newer on the build machine (m27aot compiles the lifted code with it).

## Using it as a library

The crate is a library with a thin binary on top. A front end written in Rust (the Windows installer) calls
`anathema_core::{check, disks, fetch, build, write_stick, report}`, passing typed options (`FetchOptions`,
`BuildOptions::new(cache, out, password)`, `WriteStickOptions`, `ReportOptions`), and gets the same JSON events as the
binary through `anathema_core::set_event_sink(|event: &serde_json::Value| ...)` instead of stdout. The functions return
`Err` where the binary prints an `error` event (`err.downcast_ref::<anathema_core::Fail>()` gives its `code` and `hint`)
and never emit `done`/`error` themselves; `fetch` returns 3 when the license was not accepted, like the binary's exit
code. The password goes in `BuildOptions`, not through stdin. `build` and `write_stick` block for a long time: run them
on a worker thread.

## Build steps

`extract`, `aot`, `root`, `apfs`, `kernel`, `esp`. Each leaves a stamp in `OUT/.done` and is skipped on the next run
while its inputs are the same. `build` runs on Linux and macOS; Windows has `check`, `disks`, `fetch`,
`write-stick` and `report`.

## Open points

- Nine Intel platform kexts have no 27.3 x86_64 build and are linked from the 26.7.3 KDK.
- The Kernel Debug Kits are downloaded from the pinned dortania mirror, not from Apple (Apple's needs a developer login).
- The installed system does not log in by itself: `--user NAME` and the password on stdin (`--password-stdin`) make
  the account, and the boot stops at the login window. `--test-autologin` is for test VMs only: without it no
  `autoLoginUser`, `autoLoginUserScreenLocked` or `kcpassword` is left in the tree. Typing the password at the login
  window works (QEMU on 26C62, the Dell OptiPlex 9020 on the release candidate, see `PROGRESS.md`); the first unlock
  can take about two minutes. The HP ProDesk has not been tried.
- `--aot-from DIR` takes the `<path>.x86` files of an earlier m27aot run (for example `tools/m27/aot/work/all`)
  instead of recompiling those programs.
- `--aot all` recompiles every program the old pipeline took from Tahoe. Most of those builds have never been booted.
