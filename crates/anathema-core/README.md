# anathema-core

The one binary every installer front end drives. The contract is `docs/installer-spec.md`.

```
anathema-core check
anathema-core disks
anathema-core fetch --accept-license [--cache DIR]
anathema-core build --cache DIR --out DIR --password-stdin [--assets DIR] [--source PKG|URL] [--aot all|minimal|none] [--aot-from DIR]
                    [--jobs N] [--size BYTES] [--user NAME]
anathema-core write-stick --disk ID --confirm ID --out DIR [--allow-fixed]
anathema-core report [--out DIR] [--esp MOUNTPOINT] [--zip FILE]
```

`write-stick` takes `--out` (the `build` output) in addition to the spec's `--disk` and `--confirm`.
`--disk image:PATH` writes a stick image file, for tests and virtual machines.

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

Error codes: `license`, `fetch`, `assets`, `space`, `platform`, `args`, `confirm`, `disk`, `system-disk`,
`fixed-disk`, `too-small`, `admin`, `failed`.

## Assets

`build` needs a folder next to the program (or `--assets`) that the installer ships. None of it is Apple's:

| file | made by |
| --- | --- |
| `BOOTX64.EFI` | `cargo build --release --target x86_64-unknown-uefi -p anathema-xboot` |
| `AnathemaAccel.kext/` | `tools/m27/kext/AnathemaAccel/build.sh`, once per source change, on a Mac |
| `m27aot` | `cargo build --release` in `tools/m27/aot` |
| `rt/` | `m27aot --build-rt rt --sdkfree` |

`build` also needs `clang` 17 or newer on the build machine (m27aot compiles the lifted code with it).

## Build steps

`extract`, `aot`, `root`, `apfs`, `kernel`, `esp`. Each leaves a stamp in `OUT/.done` and is skipped on the next run
while its inputs are the same. `build` runs on Linux and macOS; Windows has `check`, `disks`, `fetch`,
`write-stick` and `report`.

## Open points

- Nine Intel platform kexts have no 27.3 x86_64 build and are linked from the 26.7.3 KDK.
- The Kernel Debug Kits are downloaded from the pinned dortania mirror, not from Apple (Apple's needs a developer login).
- The installed system does not log in by itself: `--user NAME` and the password on stdin (`--password-stdin`) make
  the account. `--test-autologin` is for test VMs only. Typing a password at the login window currently hangs on this
  port (see `tools/m27/r273/RELEASE-NOTES.md`), which blocks a release.
- `--aot-from DIR` takes the `<path>.x86` files of an earlier m27aot run (for example `tools/m27/aot/work/all`)
  instead of recompiling those programs.
- `--aot all` recompiles every program the old pipeline took from Tahoe. Most of those builds have never been booted.
