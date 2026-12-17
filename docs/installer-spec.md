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
| `anathema-core update --out DIR --assets DIR` | Run on the installed Anathema, as root. Adds the signed drivers the companion app staged (see below). |
| `anathema-core report` | Collects logs and the last `\anathema\report.txt` from a stick into one zip for `#hardware-reports`. |

Progress events: `step` (id, title), `progress` (done, total, unit), `log` (level, text), `warn`, `error`
(code, text, hint), `done`.

## `update`: signed drivers

Options: `--cache DIR` (KDK download), `--store DIR` (default `/Library/Anathema/Drivers`), `--esp-image FILE` (a bare FAT32 image instead of the running system's partition), `--test-vm`, `--allow-new-build`.

1. Reads `anathema/drivers/` on the raw ESP: the signed manifest and list of withdrawn versions, and the kext tars. Every tar must be listed with its size and sha256 and be one of the 7 kexts the core links (`AnathemaAccel`, `AnathemaACPIPlatform`, `AnathemaAMFI`, `AnathemaUSBMap`, `AnathemaGbE`, `AnathemaHDA`, `AnathemaFB`; enough for beta1, any other name refuses the whole set). It refuses withdrawn versions (the ESP list or the fetched one), a version older than one already added (drivers versions are their own line; `min_from` is checked against the newest added one, and not at all when none was added), and a system update that waits for a restart. Staged drivers also need `EnableDriverUpdates`, and a wanted build `EnableMacOSBuildUpdates`, in the root-owned `/Library/Anathema/features.json` (the [companion's switches](companion-app.md#drivers-and-new-macos-builds); code `off`); relinking from the store does not. A staged version older than `/Library/Anathema/drivers-highwater` is refused, and `update` raises that mark before it writes a newer one.
2. Links the kernel collection: the kexts in `--assets`, replaced by those in the store (checked again, withdrawn ones dropped), replaced by the newly staged ones.
3. Writes only `anathema/xkernel` and `anathema/xkc.bin`, keeps the old ones in `anathema/prev/`, reads them back and puts the old ones back on failure. `xargs.txt` and `EFI/` are not touched.
4. Then saves what it linked, with the signed manifests, in the store and removes `anathema/drivers/`.

With nothing staged it relinks from the store alone, which is how the drivers come back after a system update and how a withdrawn one is removed; `no-drivers` means both are empty.

**System updates keep the drivers.** While the store holds a driver that verifies and is not withdrawn, the companion's helper replaces neither `anathema/xkernel` nor `anathema/xkc.bin`; it applies the rest, names only those files in `update-pending` and the undo record, ends with "Kept your current kernel because of <names>. Drivers need relinking. Restart to use the rest." and sets `kernel_held` (true) and `held_driver` (the stored drivers' names, comma separated) in `status.json` and `install.json` (both removed from `install.json` by `update`; `status.json` follows at the helper's next job). The relink links the `--assets` kexts, so the kernel the system update shipped is not used. Undo leaves both kernel files too while a stored driver verifies, and restores the rest. The loader's own rollback after failed boots restores every file named in `update-pending`; a held kernel is not named, and `update` does not run while one is pending. An update of only the kernel is refused, and so is asking for another macOS build.

**Required before drivers are enabled: apply, then relink.** A held system update only takes full effect once the kernel is relinked with its own kexts. So system releases must carry signed kext inputs, and the image must carry an x86_64 `anathema-core` and a KDK cache to relink with. `update` itself links only the `--assets`, stored and staged kexts, not anything a system release brought.

A wanted macOS build (`anathema/wanted-build.txt`) is verified and then refused; replacing the system is not implemented. There is no boot fallback: a kext that panics needs the USB stick to restore `anathema/prev/`.

## Flow (the same in every front end)

1. **Welcome.** What Anathema is, what doesn't work yet (from the core, not hard-coded), and a link to the FAQ.
2. **Check this PC.** Run `check` and show the results grouped by device. An `unsupported` CPU or a missing UEFI
   blocks the flow. Everything else is a warning the user can continue past. If the stick is built on a
   different machine than the target, say so and allow skipping the check.
3. **License.** Show Apple's license text from `fetch` and make the user type or press "Agree". There is no default.
4. **Download and build.** Show one progress view over `fetch` and `build`, with a disk-space check first
   (about 40 GB free). Cancelling is safe, and resuming works later.
5. **Choose the stick.** Only removable disks of 32 GB or more are listed. The running system disk is never
   listed, and fixed disks are hidden unless an "advanced" toggle is on.
6. **Erase warning.** Use the M27Installer wording: the disk name, its size, the volumes on it, and that
   everything on it will be erased. The user has to retype the disk name. There's no "don't ask again".
7. **Write and verify.**
8. **Next steps.** BIOS settings for the detected board (UEFI, Secure Boot off, CSM off, SATA mode), how to
   pick the boot device, and what to send if it fails (`report`).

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
