# Flasher contract

What the three native apps (WinUI 3, SwiftUI, GTK4) and the terminal app do. They are USB flashers: they put the
Anathema **online installer** (a small live image, about 1.5 GB) on a USB drive. Nothing is built or downloaded from
Apple on this PC; the PC that boots the drive does that. This replaces `CONTRACT.md` (which drove `anathema-core`).

Looks and words come from `DESIGN.md` (tokens, components, the "USB drive" vocabulary). This file is the behaviour.

## One implementation

Every app runs the `anathema-flash` program (crates/anathema-flash) as a child process and shows its events. No app
downloads, hashes, verifies a signature, lists disks or writes a byte itself. `anathema-flash` sits next to the app
(`anathema-flash.exe` on Windows; in `Contents/MacOS/` or `Contents/Helpers/` on macOS; beside the binary on Linux).
`ANATHEMA_FLASH=/path` overrides it for development.

stdout is one JSON object per line. Ignore unknown events, unknown fields and lines that are not JSON. Drain stderr.
Exit code 0 is success (a `done` event was also sent). On failure show the last `error` event's `text` and `hint`;
with none, show the exit code and the end of stderr.

## Commands

| Step | Command | Privileges |
|---|---|---|
| download and check | `anathema-flash fetch --json --cache C` | none |
| list drives | `anathema-flash disks --json` | none (listing needs no administrator) |
| write and check | `anathema-flash write --json --image F --sha256 H --disk ID --model M --size N --identity I --confirm TEXT` | **administrator** |

`C` is `%LOCALAPPDATA%\Anathema\flash` on Windows, `~/Library/Caches/Anathema/flash` on macOS and
`${XDG_CACHE_HOME:-~/.cache}/anathema/flash` on Linux, always passed explicitly because an elevated process has another
home. `--version X.Y.Z`, `--base URL-OR-FOLDER` exist for tests; do not offer them in the UI.

## Events

| event | fields | meaning |
|---|---|---|
| `step` | `id` (`sums` `download` `verify-image` `disks` `unmount` `write` `readback`), `title` | a new stage; `progress` belongs to the latest one |
| `progress` | `done`, `total`, `unit` (`bytes`) | `total` can be 0 while unknown |
| `log`, `warn` | `text` | extra information, shown small |
| `disk` | `id`, `model`, `size`, `bus`, `removable`, `system`, `ok`, `why`, `reason`, `volumes`, `partitions`, `serial`, `identity`, `confirm` | one drive. **Offer only `ok: true`**, and show those with `reason` `not-alone` with their `why`, a sentence in plain words. `identity` says which drive it is: hand it back unread. `confirm` is what the person types |
| `fetched` | `path`, `sha256`, `version` | the image is on disk and verified; pass `path` and `sha256` to `write` |
| `next` | `steps` | the plain next steps; show them as a numbered list, unchanged, in order |
| `error` | `code`, `text`, `hint` | why it stopped |
| `done` | | finished |

## The flow

1. **Welcome.** What this does in two sentences, what it erases, "Begin".
2. **Getting the installer.** Runs `fetch`; shows the step titles and a progress bar. The person plugs the drive in
   meanwhile. Cancel kills the child (and with it the download, which resumes next time). Error: text, hint, "Try again".
3. **Choose a USB drive.** Runs `disks`, shows the `ok` ones (model, size, id, serial number, volumes), refreshes by itself every 2 seconds and has a
   "Look again" button. Empty: "No USB drive found. Plug one in (2 GB or bigger)." A drive
   that can't be told from another one (`not-alone`) is shown with its `why` and can't be chosen. One line: "Drives inside this computer
   are never offered." No "show fixed disks" switch, no `--allow-fixed`.
4. **Confirm the erase.** "This erases the whole drive. Everything on it is lost." Drive name, size, id, serial number,
   volumes. The person types `confirm` exactly: the drive name and the end of its serial number, as many characters as
   make it unlike every other drive that is plugged in. Never make this text up in the app. The danger button "Erase and
   write" is enabled only when the text matches. Before writing, run `disks` again and stop with "That drive changed. Pick
   it again." if the drive is gone, is no longer `ok`, or has another model, size, `identity` or `confirm`. (`write` checks
   all of this again; this is for the message.)
5. **Writing.** Runs `write` with administrator rights (below). Steps: check the image, write, check the drive.
   It cannot be cancelled once started: the window says so and asks before closing. A declined prompt is shown as
   "Administrator access is needed to write the drive. Nothing was written." with "Try again".
6. **Done.** The `next` steps as a list, "Close" (and on a failure the text and hint). Nothing about macOS downloads here.

Only the drive name, never an internal disk, a system disk or one under 2 GB, reaches step 4. That is `write`'s rule too:
it refuses anything else with an `error` (`system-disk`, `internal-disk`, `too-small`, `disk-gone`, `disk-changed`,
`not-alone`, `disk-unknown`, `not-confirmed`) and touches nothing.

`write` checks the image first. Then, with nothing slow in between, it lists the drives, compares, unmounts and opens the
drive, and asks the open handle which drive it is (serial number, model, size, and a number the system gives a drive each
time it is plugged in) before anything on it is changed. The same handle is cleared, written and read back, so a drive
that takes over the name at any moment is not touched. A drive without a serial number has to be the only removable one
plugged in, and two drives with the same number are both refused.

## Elevation

Only `write` is elevated, and the app asks at the moment the person presses "Erase and write".

- Windows: `ShellExecute` with verb `runas` cannot redirect output. Run `cmd.exe /c ""flash.exe" write ... > "events.jsonl""`
  elevated (hidden window) and follow the file from a private folder under `%TEMP%`. The writer is over when `done` or
  `error` appears in the file, or the process handle (from `ShellExecuteEx`) signals.
- macOS: `osascript -e 'do shell script "…" with administrator privileges'` returns its output only at the end: redirect
  to a file in a private (0700) temp folder and follow it. Quote every argument for the shell.
- Linux: `pkexec anathema-flash write …` keeps the pipe. Already root: run directly. Install the polkit policy that
  already exists in `installers/linux/dist/`.

## Testing (no hardware)

Debug builds of `anathema-flash` have test hooks (release builds ignore them): `ANATHEMA_FLASH_FAKE_DISK=/path/file`
makes the only drive a plain file called `Test drive (file)` (id `testfile`) and needs no elevation, so an app must skip
the administrator prompt when that variable is set. `ANATHEMA_FLASH_TEST_KEY` makes it accept a test release signed
with a throwaway key; `anathema-flash test-release --out DIR --version 0.0.1 --mb 8` makes one and prints its key,
digests and sizes. Point it at that folder with `ANATHEMA_FLASH_BASE=DIR/rel` and `ANATHEMA_FLASH_VERSION=0.0.1` (the debug `fetch`
reads them itself; the apps pass nothing extra). Every app has an **auto mode**,
`ANATHEMA_FLASH_AUTORUN=1`, that does the whole flow by itself (first drive, types its name, writes) and exits 0 when it
reaches Done and 1 otherwise, printing the `next` steps. CI uses it, and the logic behind it (the controller, not the
widgets) has unit tests that run the real `anathema-flash` against the fake drive.
