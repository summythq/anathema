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

## Installer updates

The installer checks for a newer installer and offers it. It never blocks, never shows an error for this, and never
runs during a build or a write.

**Source.** GitHub Releases of `summythq/anathema`. Call
`https://api.github.com/repos/summythq/anathema/releases?per_page=100` without a token, with
`User-Agent: Anathema-Installer/<version>` and `Accept: application/vnd.github+json`. Take the newest release that is
not a draft, not a prerelease, and whose `tag_name` matches `^installer-v(\d+)\.(\d+)\.(\d+)$`. Ignore every other tag.
Versions are `major.minor.patch` numbers compared number by number (1.10.0 is newer than 1.9.0). There are no
pre-release parts.

**When.** At most one check per launch, plus one when the Welcome screen is shown. The last result is cached for 6
hours. The timeout is 5 seconds. A rate limit, no network, a bad answer or any other error means: do nothing, say
nothing.

**Release assets.**

- `Anathema-macos-<ver>.zip`, `Anathema-windows-<ver>.zip`, `Anathema-linux-<ver>.tar.gz`: one per platform.
- `SHA256SUMS`: line 1 is `version: X.Y.Z` (the release tag without `installer-v`, LF ending), then `sha256sum`
  format, one line per asset, `<hex>  <asset name>`. `sign-sums.sh` adds the version line before it signs. An installer
  takes the version only from a `SHA256SUMS` whose signature verified, and refuses a missing line or a version that is
  not newer than its own.
- `SHA256SUMS.sig`: base64 of the raw 64 byte Ed25519 signature over the exact bytes of `SHA256SUMS`, made on the
  machine that holds the release key with `tools/release/sign-sums.sh <tag>`, while the release is still a draft.
- `installer-manifest.json` and `installer-manifest.json.sig`: `{"installer":"1.2.3","core":"<core version string>","assets":"<assets version string>","notes":"..."}`.
  The `.sig` is base64 of the raw Ed25519 signature over the exact bytes, with the system update key. A missing or bad
  signature, or an `installer` that is not the tag's version, means no offer. The Windows app requires it, so every release must
  sign this file as well as `SHA256SUMS`.

Each app carries `bundle.json` in its resources, written at build time: `{"installer":"1.2.3","core":"...","assets":"..."}`
(`"unknown"` when a version is not known).

**Core releases.** Tag `core-vX.Y.Z` with `core-manifest.json`, `core-manifest.json.sig` (signed the same way) and the
bundles: `{"format":1,"version":"X.Y.Z","macos":"26C62","notes":"","bundles":{"linux-x86_64":{"name":"...","sha256":"...","size":1,"aot_h_sha256":"..."}}}`.
Welcome lists the verified ones, newest selected, plus the built-in bundle, which is the offline fallback.

**Decision.** Offer an update only when the release tag and the manifest's `installer` (the tag, without a usable
manifest) are both newer than the app's own version. Otherwise offer nothing. `core` and `assets` alone never make an
offer: a release that changes them needs a new installer version.

**What the user sees.** A small banner that does not block anything, in the kit's style (white box, 2 px ink border,
hard shadow, no hazard stripe because it is not a warning): "A new version of Anathema is available." with the buttons
"Update" and "Later". Later hides it until the next launch. While a build or a write is running the banner is held
back and an Update click is refused. The installer's version is always shown in the window footer ("Anathema 1.2.3").

**Update action.**

1. Download `SHA256SUMS` and `SHA256SUMS.sig` and verify the signature. A missing or wrong
   signature refuses the update: say it isn't signed by Anathema and offer the release page.
2. Download this platform's asset, compute its sha256 and compare it with its line in `SHA256SUMS`. A mismatch or a
   missing line refuses the update.
3. Check the platform signature. macOS: `codesign --verify --deep --strict` must pass, and if the running app has a Team
   ID the new app must have the same one.
4. Replace the app and relaunch.

If the app cannot replace itself (read-only location, translocated, or any failure), open the release page in the
browser instead. Never leave a half-replaced app: the old one stays until the new one is in place.

**Trust limit.** The Ed25519 signature says the project made `SHA256SUMS`, so a compromised release without the key
is refused.

**Testing.** `--mock-update` replays a canned newer release with no network. `--mock-update=fail` does the same but the
update itself fails, to show the browser fallback.
