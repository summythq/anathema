# Demo videos: shot lists and narration

Five clips. Narration is read over the footage, so it only says what the take shows. Lines marked
**(only if seen)** stay out unless that take shows it. Nothing here gets posted without a human look.

Rules for every clip: no passwords on screen beyond the masked dots, no private paths, and do not
name Apple's translation technology. Cut long waits in the edit and say so with a "time skipped" card.

## 1. Install from the Windows EXE

Record with `record-windows.ps1` on the test PC (`start`, `mark`, `stop`). Clicks are by hand until the
EXE has had one full run. The write step erases a USB drive, so check the drive name before typing it.

| Mark | On screen | Narration |
|---|---|---|
| welcome | "Macos 27, on a PC.", Begin | This is the Anathema installer for Windows. It builds a USB drive that boots macOS 27.3 on a regular PC. |
| check | "Will it run here?", Next | It reads the hardware first, so you know before you download anything. |
| license | "Apple's terms.", Agree | You read Apple's terms and agree to them yourself. |
| account | "Choose a login.", Download & build | Pick the user name and password for the new system. |
| build | "Building the installer." | It downloads the parts from Apple and builds the system on your own machine. This is the long part. (time skipped) |
| usb | "Choose a USB drive.", Select, Next | Pick a USB drive of 32 gigabytes or more. |
| confirm | "This erases it.", Erase and write | Writing erases that drive, so it asks you to type its name first. |
| write | "Writing the USB drive." | It writes the drive and then checks it. |
| done | "Ready to boot.", Finish | Done. Plug it into the PC and pick it in the boot menu. |

## 2. Boot to the login window

Script: `boot.demo` (clips 2 and 3 are one take). Needs a disk with autologin off.

| Mark | On screen | Narration |
|---|---|---|
| power | firmware | Power on. This is a virtual PC running in QEMU. |
| loader | loader and kernel text | Anathema's own UEFI boot loader starts the macOS 27.3 kernel. No OpenCore. |
| login | login window | And this is the macOS login window. |

## 3. Password to desktop

| Mark | On screen | Narration |
|---|---|---|
| password | masked dots | Type the password you chose in the installer. |
| desktop | Finder, menu bar, Dock | The desktop. Graphics are drawn by the processor, so it is slower than a real Mac. |

Say "virtual machine" for this take. Real hardware footage is filmed separately by a human.

## 4. Arm64 app translation

Placeholder until it can be recorded: the screenshots in the hub build
"arm64 app translation kit 3 result (26C62 guest)". Translation is merged but **not part of the beta1
bundle** and nothing starts it automatically, so the narration must not suggest it just works on install.

| Mark | Still | Narration |
|---|---|---|
| problem | an arm64-only app | Many newer Mac apps ship for Apple silicon only. |
| translate | RRTest window | We are building a translator that converts them on the PC itself. Here is a test app running after translation. |
| maccy | Maccy history list | And Maccy, a real clipboard manager, listing its history. |
| status | title card | Early work. It is not in the beta yet, and its menu bar icon does not show. |

## 5. Companion app: update and undo

Script: `companion.demo`. The update is a **test release served from the host**, signed like a real one.
Say that. Its only change is one boot argument.

| Mark | On screen | Narration |
|---|---|---|
| open | This Mac | Anathema.app comes with the install and shows what this PC is running. |
| check | "A new version of Anathema is available." | Check for updates. Here is a test release. |
| install | progress, "is installed" | The app verifies the signature, installs it and keeps the old version. |
| restart | reboot | Restart to use it. (time skipped) |
| confirmed | "You are up to date.", new version | After the restart the new version is in place. |
| undo | "Go back to Anathema 0.1.0?" | Something wrong? Undo the update. Your files are not touched. |
| restored | This Mac, old version | Restart again, and the previous version is back. |
| report | Report screen | Reporting a problem opens a filled in page in your browser. The app itself sends nothing. |
| links | Links screen | Discord, website, GitHub, release notes and the FAQ are one click away. |

Stop on the Report screen. Do not press "Report a problem" with a network up.
