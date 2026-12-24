# Anathema installer spec (draft, 2026-12-10)

**Implementation note, December 13.** This is a design draft. The [prototype at 3278b2a](https://github.com/summythq/anathema/tree/3278b2a170e7afa8a0272833c212b701c7f0242b/crates/anathema-core) exposes both a Rust library and a CLI on a separate branch. Its CLI takes `--password-stdin` for `build` and `--out DIR` for `write-stick`. The builder checks the runtime manifest. See the [tester guide](install.md) for the tools in this checkout.

The four proposed front ends are Windows (C#, WinUI 3), macOS (Swift, SwiftUI), Linux (native GTK4/libadwaita),
and a cross-platform TUI (Rust, ratatui). Each front end is a thin shell over one core binary, `anathema-core`
(Rust). The front ends never touch disks or Apple files directly: they run core subcommands and read the JSON
progress events it prints. Each front end is written natively for its platform. Only the core is shared.

## Core CLI (the contract)

Every command prints JSON lines on stdout: `{"event": "...", ...}`. Exit code 0 means success.

| Command | Does |
|---|---|
| `anathema-core check` | Hardware report: CPU vendor/family/model, RAM, firmware (UEFI or not, Secure Boot state), storage controllers and their mode, GPU, NIC, USB controllers. Each item gets `supported` / `partial` / `unsupported` / `unknown`, decided from the compatibility table (`docs/hardware.md`, shipped as JSON in the core). |
| `anathema-core disks` | Removable and fixed disks: id, model, size, bus, partitions, mounted volumes, and whether it holds the running OS (never offered). |
| `anathema-core fetch --accept-license` | Fetches Apple's 27.3 installer from Apple's catalog straight to a cache folder, with resume and sha256. Without the flag it prints the license and exits with code 3. |
| `anathema-core build --cache DIR --out DIR` | Extracts the inputs, builds the root tree, applies the fixes and writes the APFS image plus the ESP tree. This is resumable per step. |
| `anathema-core write-stick --disk ID --confirm ID` | Partitions the stick (GPT: ESP FAT32 + APFS), writes the ESP files and the APFS image, then verifies. `--confirm` must repeat the disk id. |
| `anathema-core report` | Collects logs and the last `\anathema\report.txt` from a stick into one zip for `#hardware-reports`. |

Progress events: `step` (id, title), `progress` (done, total, unit), `log` (level, text), `warn`, `error`
(code, text, hint), `done`.

## Flow (the same in every front end)

1. **Welcome.** What Anathema is, what doesn't work yet (from the core, not hard-coded), and a link to the FAQ.
2. **Check this PC.** Run `check` and show the results grouped by device. An `unsupported` CPU or a missing UEFI
   blocks the flow. Everything else is a warning the user can continue past. If the stick is built on a
   different machine than the target, say so and allow skipping the check.
   Once the network is up, `driver-list` fetches the list of drivers people made (summythq/anathema-drivers) and
   prints a `driver` event (`hardware`, `name`, `level`) for each part of this PC it has one for. It reads only, sends
   nothing about the PC, and installs nothing. A part with no driver in Anathema then names the one from the list.
   Without a list the page is unchanged.
3. **License.** Show Apple's license text from `fetch` and make the user type or press "Agree". There is no default.
4. **Download and build.** Show one progress view over `fetch` and `build`, with a disk-space check first
   (about 40 GB free). Cancelling is safe, and resuming works later.
5. **Choose the stick.** Only removable disks of 32 GB or more are listed. The running system disk is never
   listed, and fixed disks are hidden unless an "advanced" toggle is on.
6. **Erase warning.** Use the M27Installer wording: the disk name, its size, the volumes on it, and that
   everything on it will be erased. The user has to retype the disk name. There's no "don't ask again".
7. **Write and verify.**
8. **Next steps.** Save the BitLocker recovery key first, if Windows uses it. BIOS settings for the detected board (UEFI,
   Secure Boot off, CSM off, SATA mode), how to pick the boot device, and what to send if it fails (`report`).

The install onto the PC's internal disk happens later, from the booted stick (the r273 USB installer app), not
in these front ends. `build` puts that app on every stick, from `assets/M27Installer.app`.
`build` also puts the companion app (`/Applications/Anathema.app`, translated from the arm64 bundle in
`assets/Anathema.app`) and its update daemon into every system.

## Rules

- No Apple bits are shipped or hosted by Anathema. Everything comes from Apple's servers on the user's machine.
- Never run or enable Apple Software Update. Updates come from Anathema's signed manifest (`docs/release-format.md`).
- Admin rights are asked for only for `write-stick`, and only at that step. Elevation goes through the platform's
  own mechanism (UAC, the macOS authorization prompt, polkit).
- Logs never contain serial numbers, MAC addresses or user names. `report` scrubs them in the same way as the loader.
- Accessibility: full keyboard navigation, VoiceOver, Narrator and Orca labels, and no colour-only status.

## Per platform

| | Windows | macOS | Linux | TUI |
|---|---|---|---|---|
| Language/UI | C#, WinUI 3 | Swift, SwiftUI | C or Rust? GTK4 + libadwaita (decide) | Rust, ratatui |
| Package | MSIX + signed exe | notarized .app in a dmg | .deb, .rpm, Flatpak | single binary per OS |
| Disk access | `\\.\PhysicalDriveN` via core | `/dev/rdiskN` via core | `/dev/sdX` via core, polkit | same as host |
| Updates itself | via the same release manifest | same | the distro package or the manifest | the manifest |
