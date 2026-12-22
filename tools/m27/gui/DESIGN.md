# The graphical installer: design

Experimental, alongside the beta1 text installer (`tools/m27/online`), not replacing it. It drives the same
`anathema-core` through the same JSON event stream, and keeps the text installer's safety rules.

Status of each part is in [README.md](README.md#status). This file says what is being built and why.

## 1. What the user goes through

A desk, a list of steps on it at the left so that what is behind and what is ahead is always in view, and one
window, which says one thing and asks for at most one decision.

| Step | Headline on the desk | What it says | What it asks | Skipped by itself |
|---|---|---|---|---|
| Welcome | macOS 27, on a PC. | what happens, how long, what is erased, that it is early research | keyboard layout (applies at once) | |
| Network | Get online. | connected or not, in plain words | only when the cable fails: Wi-Fi, manual IPv4 | yes: a working cable never shows it |
| Check this PC | Will it run here? | each part with a Works / Partly / Not yet chip | nothing | |
| Drivers | Find drivers for this PC?, then Extra drivers. | first a question; then the drivers to add (ticked only when tested on a real PC), the parts every install covers and the parts without a driver | Check my PC or Skip (Return does neither); which drivers | yes: an engine without the `drivers` commands, once asked |
| License | Apple's terms. | Apple's license text for the build, scrollable | Agree or Disagree (Return does neither) | |
| Choose a drive | Choose a drive. | every drive, what is on it, why some are unavailable | which drive; then a hazard-striped question that names the drive and what is lost | |
| Account | Choose a login. | that the download already runs | full name, user name, password twice | |
| Install | Installing macOS. | the step, one bar, one time, every step done and to come; Details for the log | nothing | |
| Done | Ready to start. | what to do next | Restart or Shut down | |

The order is set by two rules. The hardware summary and the licence come **before** the point of no return, and
the point of no return (the erase confirmation) comes **as early as possible after them**, because the download
needs the target disk for its space: the disk is erased and the download started while the user is still typing
their name. The build starts the moment both the download and the account are there.

States every screen has, beyond the happy one: waiting (a spinner with what is being waited for), empty (no
disk, no Wi-Fi network, no adapter), refused (why, and what to do), failed (what stopped, the core's own hint,
"Try again" that resumes). Screenshots of all of them are made by `anathema-installer --shots`.

### Words

Plain language, no jargon the user did not bring: "Preparing macOS for this PC", not "AOT"; "The network did
not give this PC an address", not "DHCP timeout". Times are never falsely exact: "about 25 minutes left",
"less than a minute", and "usually about 45 minutes" while the estimate still rests on typical numbers.
Technical detail (device ids, the core's own text, the log) is one level down, behind "Details", in mono.

Written for someone who has never heard of a kext (the review of 2026-12-18):

- **A drive is named the way its owner would name it:** size and maker, "your 500 GB Samsung drive". The model
  string as the maker wrote it is the small second line on the drive screen and in the erase question; a maker
  the model does not reveal is left out ("your 200 GB drive").
- **A time that was measured and a time that is guessed never look alike.** In the step list a finished step
  reads "took 2 min 04 s" in ink, the running one "now", a step ahead "about 4 minutes" in grey; a step that
  was over at once shows no time.
- **No build ids in sentences.** The sidebar's small grey lines and the About window carry them.
- **Stopping says what it costs:** the drive by its name, that it is left unusable, that nothing else in the PC
  is touched; the choices are "Keep installing" (the default) and "Stop".
- **The last screen says what to do if macOS does not start** (the boot-menu key, then where to ask), instead of
  a caveat nobody can act on.
- **The debug port's note is "Remote help is on"**, shown only when the boot parameter opened the port; its
  number is in the About window.
- **Whether the network adapter works in macOS** is the core's verdict from its hardware table; what the table
  does not list is "we don't know yet", never "no driver".

### Keyboard and pointer

Everything works with the keyboard alone: Tab and Shift+Tab move, Enter and Space press, Enter does the screen's
main action when no button has the focus, Escape closes a dialog, arrows and Page keys scroll the licence. A
focus ring is drawn only while the keyboard is steering. Mice, touchpads (tap, two-finger scroll) and
touchscreens work through evdev. Nothing depends on colour alone: every state has an icon and words.

## 2. Look

Not this installer's own: it is the project's design system, so the graphical installer reads as the same
product as the USB installer apps.

- **Authority.** The brand kit (edition 3, "The Screen", December 2026) first, then `apps/shared/DESIGN.md`,
  which applies it to apps. `installer/src/theme.rs` and `widgets.rs` follow DESIGN.md token for token and
  component for component (sections 2 and 5), draw the shared art from `apps/shared/art/*.json`, and use the
  faces the Linux installer ships. Where the kit and DESIGN.md differ the kit wins; those places, and the
  components this installer had to add, are in [DESIGN-GAPS-PROPOSAL.md](DESIGN-GAPS-PROPOSAL.md).
- **The idea.** A grey 1-bit desk with white windows on it. What we say is set in condensed Garamond, what the
  machine says in Pixelify Sans, machine text in Martian Mono. Ink borders, hard shadows, one red. Light only.
- **Composition.** The installer is the whole screen, so it is the desk itself: a menu bar on top (the pixel
  mark, Keyboard, Shut down; on the right the layout and the connection), the steps on the bare desk at the
  left, one editorial line right-anchored above one window with a striped title bar. Dialogs are windows too.
- **Warnings** wear the kit's 45 degree hazard stripes down the left edge; the erase question is one. Notes get
  the ink bar. Signal green appears only on the "Works" chip.
- **Motion.** None: hard cuts. The one moving thing is the stepping block of the indeterminate bar.
- **Scale.** DESIGN.md's window (982 x 704 points and up) fills the screen. The scale moves in quarter steps
  so borders and the pixel art land on whole device pixels: 1 up to 1366x768, 1.5 at 1080p, 2 at 1440p, 3 at 4K.
- **Words.** DESIGN.md's vocabulary and tables wherever it has them: "drive" (never disk or stick), the step
  titles of 7.2, the failure messages of 7.1, the account messages of 6.4, American spelling ("License").
- The contrast pairs of DESIGN.md 2.1 are a unit test (`theme::tests`).

## 3. Toolkit and licences

| Part | Choice | Licence |
|---|---|---|
| UI | egui 0.34 (immediate mode; already used in this project) | MIT OR Apache-2.0 |
| Drawing | egui_software_backend 0.0.3: CPU rasteriser into a pixel buffer, no GPU, no windowing system | MIT OR Apache-2.0 |
| Faces | EB Garamond Cond, Pixelify Sans, Martian Mono: the files in `installers/linux/fonts`, plus a fixed 87 percent width instance of Martian Mono (`installer/assets/fonts/make-fonts.sh`) | SIL OFL 1.1, licence texts beside the files |
| Art | `apps/shared/art/mark.json`, `welcome.json`, drawn cell by cell | the project's own |
| Keyboard layouts | tables generated from xkeyboard-config (`assets/keymaps/make-keymaps.py`) | MIT/X11 |
| Display | DRM dumb buffers through the `drm` crate; fbdev as fallback | MIT |

Why not GTK4 like the Linux installer: GTK is LGPL and needs a display server; this program draws straight on
the firmware framebuffer of a 100 MB boot image, and our own code links nothing that is not MIT-compatible.
Not chosen either: Slint (GPL or royalty-bearing), Qt (LGPL/GPL), libinput and libxkbcommon at run time
(libinput needs libudev, LGPL). GPL programs are in the *image* only as separate programs (section 8).

## 4. Structure

```
tools/m27/gui/
  installer/          the program: UI, orchestration, debug port (Rust; lib + two binaries)
    src/theme.rs widgets.rs app.rs screens.rs      the look, the controls, the frame, the screens
    src/backend.rs eta.rs core.rs model.rs         commands, state, the core's event stream, time estimates
    src/platform/{mod,sim,linux}.rs                what is asked of the machine; a simulated PC; the real one
    src/runner.rs render.rs debug.rs shots.rs      one frame, the rasteriser, the debug port, the screenshots
    src/bin/anathema-fake-core.rs                  replays recorded event streams of the real core
  fakecore/           the recordings and the script that makes them from real runs
  image/              the boot image: Buildroot external tree, kernel fragments, the Ubuntu reference
  anathema-installer-debug                         the debug port's client (Python, standard library only)
```

- **One state, three readers.** Backend threads write `model::State`; the UI reads a snapshot per frame; the
  debug port serialises the same state. The UI never touches the machine, the backend never draws.
- **Platform trait.** Everything machine-specific (interfaces, DHCP, Wi-Fi, disks, partitioning, power) is
  behind `platform::Platform`. `sim` is a pretend PC with scenarios (`--sim net=wifi,fail=aot`), so every state
  of every screen can be reached on a desktop and in tests. `linux` is the boot image.
- **The core is a subprocess**, as in every other front end: `check`, `fetch` (licence preview, exit 3),
  `fetch --accept-license --license-sha256`, `build --installed --password-stdin`. The password goes to its
  stdin and nowhere else.
- **The fake core** takes the same commands and replays streams recorded from real runs (a range fetch of
  10.1 GB and a build, on the owner's PC), at any speed, with failures on request. Apple's licence text is
  replaced by a placeholder in the recordings.

### Surviving the UI (planned for M2)

The backend becomes its own process (`anathema-installer --engine`), started by init before the UI, owning the
platform and the core. The UI talks to it over a Unix socket with the same commands and state it uses in-process
today. If the UI crashes, init starts it again and it finds the installation where it is. The core runs in its
own session with no terminal, so no key combination, signal or closed console reaches it.

## 5. Doing things at once, and saying how long

- Wired DHCP is tried at boot, before the first click. The licence text and the hardware check are fetched the
  moment Apple is reachable, so both are on the screen without a wait.
- The download starts when the erase is confirmed, under the account screen.
- The core writes the macOS volume straight onto its partition (`build --target`): no image in the build area
  (27 GB less of it) and no copy afterwards. More overlap (translating while extracting) is the core's work; the
  UI follows whatever stages the stream reports.

**Estimate.** Each stage starts from what it took on the reference run (this installer's first full install:
1,335 s in a QEMU guest with 8 threads on NVMe), scaled to this PC: processor-bound work by thread count,
disk-bound work as measured. As soon as a stage reports progress, its measured rate replaces the guess (blended
in as the stage advances), and a finished disk-bound stage corrects the stages after it. The shown figure is
smoothed and rounded. Until something has been measured the screen says "Usually about …". (The first reference
was the text installer's 5,398 s run on a spinning disk; on an SSD it made the first figure half as long again
as the truth.)

**Asked of the core** (section 11): progress tagged with its step, step-end events, and a work measure for the
translation stage that is not "programs" (three programs take a third of the time).

## 6. Safety

Kept from the text installer:

- The medium the installer started from is never offered (found by an id file on the stick that matches the
  image's own id; USB and removable disks are refused anyway).
- Too-small disks, read-only disks, disks without a serial number and 4K-sector disks are shown with the reason
  and cannot be chosen.
- The disk is identified again (name, serial, size, model, the kernel's disk sequence number) immediately
  before the first write. A mismatch stops with nothing erased.
- The licence is shown in full and accepted by the user's own click; its SHA-256 is passed to the download
  (`--license-sha256`), which refuses a licence that changed. Nothing accepts it for them: in automated tests
  the debug client clicks Agree only when the digest equals the one the owner accepted for 26C62.
- The build area is encrypted with a key that is destroyed at the end.

Changed, as the owner asked:

- A disk with data may be chosen. The confirmation names the disk and lists what is on it (recognised systems,
  the largest partitions), and is answered by a click. Its signatures are wiped first (the first and last
  megabytes of the disk and of every partition).

New, from the Dell (someone stepped on the keyboard mid-install):

- **Stray input cannot stop an installation.** Stopping is two steps: a button, then a question whose safe
  answer has the focus. A destructive answer (Stop, Shut down, Restart, Erase) is taken only after **two seconds
  in which nothing was pressed**, so a leaning elbow, a cat or a double click never gets there, and a person
  reading the question does. While installing or while a question is open, a held key counts once: repeats are
  dropped. A test feeds random keys, clicks and text through five whole (fake) installations and requires each to
  end as it would have.
- Ctrl+Alt+Del, SysRq and the console's own shortcuts are off in the image; the core has no terminal.
- **Resume** is not built (after beta1). Today an interrupted installation starts over: the build area's key
  lives in memory only. What is built is that the drive is never left startable half-made, and that the next
  start knows what it is looking at (below).

New, from the Dell's first run (the PC switched itself off 84 % in, most likely from heat; its log died with
its memory):

- **The installer keeps the PC cool itself.** Every two seconds it reads every temperature that has a known
  limit: the processor's own sensors with their critical points, the firmware's thermal zones with their trips,
  the drives. With less than 12 °C to a limit it lowers the processor's allowed speed by a tenth (never under
  40 %), and raises it again by a twentieth when more than 22 °C are free; with less than 5 °C left it holds the
  core and the translators still (SIGSTOP: nothing is lost) until 15 °C are free again, and a pause ends after
  three minutes at the latest if the PC is out of danger. The screen says so without alarm ("Working a little
  slower to keep this PC cool"). The kernel's own clock policy follows the load instead of running flat out.
  A PC that gives no control over its processor's speed is only paused, and the log says that plainly.
- **A PC that goes off leaves a trail.** The target's boot partition is made at the start and mounted
  write-through; the installer's log and the kernel's are appended there every five seconds (folder
  `anathema-install-log`), with a line every thirty seconds saying the stage, the hottest sensor and its margin,
  the fan, the clock and the load. The next start of the installer can read it back (`logs --source previous`
  on the debug port).
- **A half-made drive cannot be started.** Firmware starts `\EFI\BOOT\BOOTX64.EFI` from any FAT partition it can
  read and does not always look at partition types, so the guarantee is the loader's name, not the types. The
  loader's folder is written as `anathema\loader-pending` and is renamed to `\EFI` as the very last step, after the
  final partition table is written and flushed (`target.rs`, `name_loader`). A cut before the final table leaves the
  build area in the table; a cut between the table and the rename leaves the loader's folder under its waiting name. The
  drive screen shows both as "An unfinished Anathema installation" and erases the drive like any other, after the
  same question. A final table without the waiting folder is never called unfinished: a finished installation with a
  damaged boot partition looks the same, so the screen says that instead and offers no "Start over". (Until 2026-12-19 the loader was copied under its real name before the final table: a cut in those
  seconds left a drive that started the kernel, which then waited for a root device for ever.)
- **The drive that is open is the one that was chosen.** A name such as `sda` can go to another drive a moment after
  it was looked at. Before the first write, when the drive is prepared, erased with "Start over" and finished, the
  kernel is asked about the open drive itself: its `diskseq`, size and serial number (`target.rs`, `open_drive`).
  Partitions that a tool gets by path are checked directly before the call and kept open during it.
- **The power button asks.** A press opens the Shut down question; during an installation it needs the same
  two-step patience as Stop. Wake-on-LAN is switched on for every wired card as soon as it is up, so a PC that
  is off, by the installer's doing or its own, can be started again over the network.
- `anathema.jobs=N` at start-up caps the translation jobs: a slower, cooler run, for telling heat from a fault.

## 7. Network

1. **Silently:** every wired interface (and a USB-tethered phone, which looks like one) is brought up, a link is
   awaited for five seconds, DHCP is tried. On success Apple's servers are checked (name lookup, connection; the
   licence fetch then proves TLS), the clock is set from the network, and the user never sees a network screen.
2. **The wizard,** only otherwise: what is wrong with the cable in a sentence; manual IPv4 (address, mask,
   router, DNS, checked as typed); Wi-Fi (scan, pick, password, join; open, WEP, WPA/WPA2, WPA3; hidden
   networks; 802.1X shown as not supported). A cable plugged in later is picked up without a click.
3. **When Apple cannot be reached,** the screen says which of the three it is: names do not resolve, something
   blocks the way (firewall, sign-in page), or the PC's clock is wrong.
4. **Broadcom:** brcmfmac/brcmsmac firmware is in the image. A b43/b43legacy chip gets a notice and, once there
   is any connection, a button that downloads Broadcom's driver archive (pinned by hash) and cuts the firmware
   out on the user's PC with b43-fwcutter; the firmware itself is never shipped. A chip that only Broadcom's
   closed `wl` driver supports is detected by PCI id and gets the notice without the button.
5. **Phone tethering:** Android (RNDIS, CDC ECM/NCM) needs nothing but the drivers. iPhone needs a pairing step
   (usbmuxd and libimobiledevice, about 4 MB, not in Buildroot); noted, not in the image yet.

Programs used: busybox `udhcpc` and `ntpd`, `wpa_supplicant` over its control socket. No NetworkManager, no D-Bus.

## 8. The boot image

Not Debian: a kernel, busybox, a handful of separate programs, and ours. Built with **Buildroot 2026.11**
(x86-64, musl, Bootlin toolchain), everything pinned by hash by Buildroot; our Rust programs are static musl
binaries added as a second cpio archive, so changing the UI does not rebuild the system.

- **Display:** the firmware's framebuffer through simpledrm (DRM dumb buffers), efifb as fallback. No GPU
  driver is built at all.
- **Hardware coverage: what an Ubuntu live USB can drive.** `image/board/ubuntu-reference.py` fetches the
  *generic* kernel configs of the current Ubuntu LTS and the latest release from Ubuntu's archive (checked by
  hash) and the file list of Ubuntu's linux-firmware packages; `image/board/ubuntu/reference.json` records
  versions, package files, checksums and the date. `gen-drivers-fragment.py` walks our kernel's Kconfig under
  the Ethernet, Wi-Fi, USB network, PHY, storage, SD, USB host and storage, input, HID and I2C folders and
  gives each driver the value Ubuntu gives it. Reference as of 2026-12-18: Ubuntu 26.04 LTS (7.0.0-48) and
  26.10 (7.3.0-15). Our kernel is 7.3.7, so nothing Ubuntu drives is too new for it.
- **PHY drivers are built in** whatever Ubuntu does: r8169 without `realtek.ko` fails its probe (the Dell).
- **Firmware:** exactly the files the built network and storage modules declare (`modinfo -F firmware`), taken
  from linux-firmware, limited to files Ubuntu ships, each with the licence file WHENCE names. No GPU, audio or
  Bluetooth firmware. The build fails if a built driver's declared firmware is missing and not on the list of
  known gaps (b43, and a few drivers whose firmware no distribution may ship).
- **Layers:** `anathema-installer.efi` is our own small UEFI stub (MIT) with the kernel, the initramfs and the
  command line as sections: one file for PXE and for `EFI/BOOT/BOOTX64.EFI`. Wi-Fi firmware is a squashfs beside
  it on the USB stick (`anathema/wifi.sqfs`), copied to RAM at boot. A network boot does not need it: it has a
  wire. Everything is on the stick by default, so a Wi-Fi-only PC works offline up to the download.
- **Size budget:** EFI program at most 128 MiB, USB image at most 320 MiB (the text installer: 1,536 MiB).
  Measured sizes, with and without the Wi-Fi firmware, are reported with each build.
- **Licences:** every component, version and licence is recorded (`THIRD_PARTY.md`, Buildroot's `legal-info`
  with the sources); firmware licences ship next to the firmware.

## 9. The debug port

Off unless the kernel command line has `anathema.debug=PORT,TOKEN` or `anathema.debug=IP:PORT,TOKEN` (owner's
decision: boot parameter plus token). Without a token of at least 8 characters the port stays shut. Nothing in
the UI can switch it on; when it is on, the menu bar says so. A client's first request must be `hello` with the
token; anything else, or a wrong token three times, closes the connection. Plain TCP without encryption, for a
lab network: the token crosses it in the clear. It answers only private, link-local and loopback addresses. The
token is never drawn on screen, never logged, and shown as `[hidden]` in the kernel command line that `sys`
reports. The port is built never to hand out a secret:

- screenshots have every password field painted over, also when the user chose to show the password on their
  own screen;
- typed input is acknowledged by count, never echoed;
- every log line and event passes a scrubber that cuts out each password and Wi-Fi key the installer was given,
  whoever wrote the line (a test makes the fake core print the password and checks it is gone).

Protocol: one JSON object per line. Requests `{"id": 1, "cmd": …}`, answers `{"id": 1, "ok": true, …}`.

| cmd | gives |
|---|---|
| `hello` `{token}` | protocol version, platform, uptime, versions (Anathema release, engine, installer, macOS, image) |
| `state` | screen, dialog, focus; network; hardware check; licence digest; disks; installation (stages, rates, ETA, peak memory and build area); translator backend; versions |
| `ui` | every control on the screen: kind, label, rectangle, enabled, focused |
| `events` `{since}` | the core's raw events |
| `logs` `{since, source}` | installer, core or kernel log lines |
| `sys` | interfaces, addresses, disks, memory, load |
| `screenshot` | PNG, base64 |
| `input` `{events}` | `click {x,y}`, `key {key, shift}`, `text {text}`, `scroll {dy}`, `move {x,y}` |
| `subscribe` `{events, logs, state}` | the same three as pushed lines (`{"push": …}`) as they happen |

`anathema-installer-debug` wraps it: `state`, `ui`, `watch`, `logs -f`, `shot`, `click LABEL`, `key`, `type`,
`wait --screen`. Clicking by label is what makes tests readable and robust.

## 10. Tests

- `cargo test` (no display, no network, no disk): the whole flow by clicks; licence and confirmation gates; boot
  medium and small disks unselectable; a disk swapped between choice and confirmation is not erased; a hasty
  answer does not erase; five fuzzed installations; a held key cannot stop, a person can; passwords absent from
  logs, events and every debug answer; a shown password hidden in debug screenshots; the wizard's three paths;
  keymaps; estimates; debug-port address rules; the drivers step (nothing before consent, each way it can fail).
- The image: `check-image.py` (firmware of every built network driver present), a QEMU boot from USB and from
  PXE driven through the debug port, mac80211_hwsim for the Wi-Fi wizard.

## 11. Asked of the core

1. `progress` carries `"step"`, so overlapped stages can be told apart.
2. A `step` end event (`{"event":"step","id":…,"state":"done","seconds":…}`).
3. Translation progress in a unit that tracks work (bytes of code), beside the count of programs.
4. `check` items carry `class`, `vendor`, `device` as numbers, so "Wi-Fi" need not be guessed from the text.
5. `build --keyboard` (the layout macOS starts with), so the password typed here is the password typed at the
   login window. `build --full-name` is a commit on this branch.
6. A version or receipt file in the installed system (release, engine commit, date), so a bug report can say
   what installed it.

For the extra drivers: `drivers list|fetch --cache DIR`, `build --drivers ID,ID` and the events `driver`,
`drivers`, `drivers-fetched` and `drivers-skipped` (`docs/anathema-drivers.md`). Still wanted: `drivers-fetched`
naming the drivers it added, so one that matches no part of the PC can be shown by name.

Nothing about the parts is read and nothing is downloaded before the person agrees. The drivers are fetched into
RAM when they leave the list, long before a drive is touched, and copied to the drive's cache for `build`. A list
or a download that fails never blocks the installation.

Done since: the volume is written in place (`build --target`, the installer's own copy stage is gone: what is
left of "write" is the boot partition and the partition table); `step_end`, per-step progress with rate and
`total_exact`, and parts named `step/part` are on the speed work's branch and the stage list will follow them
when they land. The UI reads 1 and 4 when present.

## 12. Decided by the owner (2026-12-18)

1. **macOS size:** the drive screen has one line, "macOS gets N GB", with a Change control (recommended, as
   much as fits, or a number); the drive view shows what stays free.
2. **Login keyboard layout:** stays open until the core can set it (11.5); the last screen says so when the
   chosen layout is not US.
3. **iPhone tethering:** yes; usbmuxd and libimobiledevice go into the image (not done yet).
4. **Debug port:** boot parameter plus token (section 9).
5. **Glue:** no C compiler in the image; m27aot makes the glue itself. If that fails in a full install, the
   evidence is reported and a musl clang is the fallback, never silently.

## 13. Versions

One place says what this is, for bug reports: the Anathema item of the menu bar opens "About this installer"
(Anathema release from the bundle's own description, macOS version and build, engine commit, installer version
with commit and date, translator backend, image id). The sidebar's last two lines carry the release and macOS
build on every screen; the last screen, the first log line and the debug port's `hello` and `state` say the
same. The engine does not write a version or receipt file into the installed system; that is asked of the core
(a small file such as `/Library/Anathema/receipt.plist` with release, engine commit and date).
