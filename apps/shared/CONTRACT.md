# Front end contract

What every installer app does with `anathema-core`. The behaviour comes from `docs/installer-spec.md`; the events
are `events.schema.json`, taken from the core as of `claude/core-cli-b21eff` (ae02848).

## Commands, exactly as run

| Step | Command |
|---|---|
| 1 Welcome | `check` (only the `limitation` events are shown here) |
| 2 Check this PC | `check` |
| 3 License | `fetch --cache C` : prints `license`, then `error` code `license`, exit 3. Exit 3 is expected here, not a failure |
| 4 Download and build | `fetch --accept-license --cache C`, then `build --cache C --out O --user NAME --password-stdin` |
| 5 Choose the stick | `disks` |
| 7 Write and verify | elevated: `write-stick --disk ID --confirm ID --out O` (add `--allow-fixed` only for a fixed disk) |
| 8 Next steps | `report --out O --zip FILE` on request |

`C` and `O` are always passed explicitly, because an elevated process has another home folder:

| OS | C | O |
|---|---|---|
| Windows | `%LOCALAPPDATA%\Anathema\cache` | `%LOCALAPPDATA%\Anathema\out` |
| macOS | `~/Library/Caches/Anathema` | `~/Library/Application Support/Anathema/out` |
| Linux | `${XDG_CACHE_HOME:-~/.cache}/anathema` | `${XDG_DATA_HOME:-~/.local/share}/anathema/out` |

## The account

The installed system never logs in by itself. Before step 4 the app asks for a user name (ASCII letters, digits or
`_`, starting with a letter) and a password typed twice (at least 4 characters). The password is written to the core's
stdin with a newline, then stdin is closed. It is never passed as an argument, logged or saved. Apps never pass
`--test-autologin`. Next steps says to log in with that name and password.

## Reading output

- stdout is one JSON object per line. Ignore unknown events and fields, and lines that are not JSON. Drain stderr.
- After `write-stick` succeeds the core sends `next` with `steps`, plain instructions. Show them as a numbered list on the
  finish screen, in this order, unchanged.
- Success is exit code 0 (the core then also sends `done`). On failure show the last `error` event's `text` and
  `hint`; with no `error` event show the exit code and the end of stderr.
- `progress` belongs to the latest `step`. Units: bytes, binaries, files.

## Safety rules (every front end, tested)

- A disk is offered only if `system` is false, and `size` >= 30,500,000,000 (a "32 GB" stick), and `removable`
  unless the user turned on "Show fixed disks (advanced)". System disks are never shown at all.
- Erase confirmation: the user types the disk name exactly (`model`, or `id` when the model is empty). No
  "don't ask again". Re-run `disks` right before writing and stop if the disk with that id is gone, has another
  model or size, or is now a system disk.
- Only `write-stick` is elevated: UAC, the macOS authorization prompt, or polkit.
- The write cannot be cancelled once started (the elevated process is not ours to kill, and half a stick is
  useless). The window warns before closing.
- Check step: the `cpu` or `firmware` item being `unsupported` blocks Next. "I'm building the stick for a different
  PC" skips the check. Secure Boot `partial` and everything else only warns.
- License: Next is an explicit "Agree" button that is not the default button, so Return never accepts.
- Disk space: before step 4, block when the volume holding `O` has less than 40 GB free (a stick already built,
  `O/.done/esp` present, skips this).
- Cancel in step 4 kills the core and its children (process group or tree). Running again resumes.

## Elevation

The elevated process's stdout cannot always be piped back:

- Linux: `pkexec <core> write-stick ...` keeps the pipe. Already root: run directly.
- macOS: `osascript` "do shell script ... with administrator privileges" returns output only at the end, so redirect
  it to a file in a private temporary folder and follow that file.
- Windows: `ShellExecute` `runas` cannot redirect. Run `cmd.exe /c ""core" write-stick ... > "events.jsonl""`
  elevated and follow the file.

A refused or dismissed prompt is shown as "Administrator access is needed to write the stick", with Retry.

## Text

Welcome: "Anathema boots macOS 27 on a regular PC. This app downloads macOS from Apple, builds an installer stick
and writes it. It is early research software." Then the `limitation` list and a link to
https://github.com/summythq/anathema/blob/main/FAQ.md

Erase warning (M27Installer's wording):

- "Warning: this erases the selected disk completely. Everything on it is lost."
- the disk name, its size, and its volumes
- "Writing ERASES the disk I choose. Everything on it (files, other systems, and all its partitions) is permanently
  lost. I have a backup." (must be ticked)
- "Type NAME to confirm that NAME (SIZE) will be erased:"

Sizes are decimal (1 GB = 10^9 bytes).

Next steps: boot the PC's firmware setup (Del or F2) and set UEFI boot, Secure Boot off, CSM off. SATA mode: AHCI,
except Intel RAID mode, which works as it is (if `check` marked a storage item `unsupported`, say to switch to
AHCI). Open the boot menu (F12 Dell/Lenovo, F11 MSI/ASRock, F8 ASUS, F9 HP) and pick the stick. If it fails: plug
the stick back into this computer, make the report, and post the zip in #hardware-reports on the Discord.
The install onto the internal disk happens from the booted stick, not in this app.

## Finding the core

Release builds run only the `anathema-core` shipped with the app. Debug builds also honour `ANATHEMA_CORE=/path`
(the mock), and then never elevate.


## Design tokens (every front end copies these exactly)

Taken from the SwiftUI installer (`installers/macos`). Sizes are points on macOS and CSS pixels elsewhere (1 pt = 1 px, no extra scaling). Faces: **voice** = EB Garamond squeezed to 80% in the outlines (so advances shrink with the glyphs; Linux ships `EBGaramondCond.ttf` made that way), **sys** = Pixelify Sans with ligatures off (bold = SemiBold 600), **mono** = Martian Mono SemiExpanded. Turn font hinting off wherever the toolkit hints.

| Token | Value |
|---|---|
| Window default / minimum | 880 x 640 / 760 x 560 |
| Desk padding | top 40, left 26, right 26, bottom 22 |
| Columns | step list 150 wide, gap 26, right column fills the rest |
| Headline | voice 48, right-aligned, gap 14 below it, 4 from the right edge |
| Panel | 2 border ink, 4 hard drop shadow, panel inset right 4 and bottom 4 |
| Title bar | 30 high, three 1 px ink lines at y 9, 14, 19, title sys 16 bold on white, 2 ink line below |
| Body padding | left/right 22, top 18, bottom 8 |
| Footer | 1 px rule (`#BDBDBF`) then 68 high, padding 16 x 6, buttons gap 6 |
| Button | sys 17 bold, padding 20 x 10, min height 44, radius 10, 2 border, margin 6; default adds a 3 ring, 2 gap, radius 15 |
| Step list | mark 26 + "Anathema" sys 17 bold, 18 below; steps sys 14, row padding 5, marker 12 (current solid ink, done 8 solid ink3, ahead 2 ink3 outline), gap 10; current bold, ahead ink3 |
| Part row | label sys 13 ink3, 92 wide, 3 down; name voice 20; note voice 17 ink2 (hwdb note verbatim); gap 12; row padding 7 top and bottom; 1 px rule under |
| Verdict chip | sys 14 bold, padding 12 x 6, 2 border; works `#C6F04E` / text `#141A04`; partly backslash hatch period 6 band 3 `#FFB4AB` on white, ink text; not yet `#4C070B` / text `#FFDAD6`; unknown `#BDBDBF` / `#3A3A3C` |
| Hazard box | 24 wide slash hatch (red `#D7191F`, period 12, band 6, white gap) + 2 ink line + 2 white; text padding 14 / 14 / 18 / 14, line gap 6; headline sys 14 bold, body voice 18 |
| Body text | voice 23 (welcome lead), 20 (bullets), 18 (box text), 17 (notes, hints); labels sys 15; small print sys 12 ink3 |
| Checkbox | 22 square, 2 ink border, 3 px tick, gap 12 to the label |
| Field | label sys 13 ink3, 4 above; box padding 10 x 8, min 38 high, 2 border, text sys 17 |
| Progress bar | 24 high, 2 border, 2 inner padding, fill ink (failed: blade) |
| Scrollbar | thin overlay, never a fat track |

### Font files (identical on every platform)

Source of truth: `anathema-web/public/fonts`. Native toolkits that cannot read woff2 convert it losslessly with fonttools (`TTFont(f).flavor=None`). Hinting off, grayscale antialiasing, no subpixel.

| Role | woff2 | sha1 of the woff2 |
|---|---|---|
| voice (EB Garamond, variable wght 400-800, use 400) | `garamond.woff2` | `5f1a1f17...` (full: 5f1a1f1750099acd21d38c2294b6732191a767a9) |
| voice, greek | `garamond-greek.woff2` | 98223b77354550ab1d0ad19ef0b8410c3cae4663 |
| sys regular | `pixelify.woff2` | 9734fd7ed1deb5c5d40fa25275a4c57954988045 |
| sys 600 | `pixelify-600.woff2` | 875a6b0911f6e299b6516ce0769033fca1996e02 |
| mono | `martian-mono.woff2` | 136b23ee8e027b717cdbe67c30f3d07b20daed3b |
| licences | `OFL-eb-garamond.txt` etc. | copy next to the fonts |

Condense: the site sets voice text at 125% width and scales X by 0.8 (`.cond`). Toolkits without a width transform use a face whose outlines and advances are scaled x0.8 (Linux: `EBGaramondCond.ttf`, made from `garamond.woff2` at wght 400 by scaling glyphs, advances and kerning by 0.8); the point size stays the table's size.

## limits.json (what does not work yet)

`anathema-hwdb/data/limits.json`, fetched by every installer from `https://raw.githubusercontent.com/summythq/anathema-hwdb/main/data/limits.json` with the copy bundled in the app as the fallback (same as compat.json).

```json
{ "schema": 1,
  "limits": [ { "text": "No Wi-Fi or Bluetooth", "detail": "optional longer plain sentence", "since": "optional release that added the line", "link": "optional page with more" } ] }
```

Only `text` is required, plain words for a person, no backticks. Unknown fields are ignored. The Rust type is `anathema_hwdb::Limits` (`Limits::embedded()` is the fallback copy).

## compat.json notes

Every `note` is a plain outcome ("Works on at least one PC like yours, not widely tested"). Ids, kext bundle ids, qemu results and other technical text live in the separate `detail` field, which installers show under a closed "Details" disclosure and the "Add my hardware" issue includes.

## Errors, waits and accessibility

- Every error shows a plain message, one thing to do, and one button (Try again / Choose another stick / Go back). The 13 core codes map in `installers/*/failures`; the code, raw text, hint, exit code and stderr tail go under Details.
- Long steps show a bar, a plain step name (`catalog` "Looking for macOS on Apple's servers...", `download` "Downloading macOS from Apple...", `aot` "Preparing macOS for this PC...", ...), a time estimate once ten seconds of data exist ("about N minutes left") and "You can leave this running."
- Confirm says "This erases everything on <stick>." and has no default button. No FAQ link until a URL exists.
- Text colors reach 4.5:1: ink3 is `#55555A`. Steps ahead of the current one are not clickable.
