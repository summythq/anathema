# Graphical installer (experimental)

A graphical installer for Anathema that starts a PC from USB or over the network, asks a few questions and
installs macOS 27.3 onto an internal drive. It sits beside the beta1 text installer (`tools/m27/online`) and
does not replace it. It drives the same `anathema-core` and keeps its safety rules. The design is in
[DESIGN.md](DESIGN.md); what it adds to the shared design system is in
[DESIGN-GAPS-PROPOSAL.md](DESIGN-GAPS-PROPOSAL.md).

## What it looks like

Pictures from `anathema-installer --shots` (the simulated PC and the fake core, 1280x800):

| | |
|---|---|
| ![Welcome](docs/01-welcome.png) | ![Check this PC](docs/14-this-pc.png) |
| ![The erase question](docs/20-disk-erase-confirm.png) | ![Installing](docs/25-install-translate.png) |
| ![Slowed to keep the PC cool](docs/25b-install-cooling.png) | ![Done](docs/30-done.png) |

## Status

| Part | State |
|---|---|
| UI, every screen and state, in the project's design system | runs on a desktop against the simulated PC and the fake core (`--shots`), and on the firmware's framebuffer in QEMU |
| Boot image (Buildroot 2026.11, kernel 7.3.7, Ubuntu's driver set, firmware with its licences) | seen in QEMU with OVMF: from the USB stick image and by PXE (one EFI file), 1280x800 and 1920x1080; netbooted on one real PC (a 2014 Dell desktop: UI, wired network, drive screen, download, unpack and translation ran; see below) |
| Network | seen in QEMU: wired DHCP without a question; the Wi-Fi wizard against a simulated adapter (mac80211_hwsim: scan, wrong password, WPA2 join); the Broadcom b43 firmware fetch with a pretended chip. Not tried: a real Wi-Fi adapter, a real iPhone or Android phone |
| Drives | seen in QEMU: NVMe and SATA, an empty drive, one with an earlier install, one with an unfinished install; the stick refused as the installer's own; a second drive that was not chosen came out byte for byte the same |
| A whole installation | seen in QEMU several times (2026-12-18/19), each followed by the installed disk starting to the login window and the desktop, twice in a row. The last of them (installer `d6861d4`) used main's own engine and nothing else; the earlier ones used an engine with extra commits that are not on main. On the real PC the first run ended at 84 % when the PC switched itself off (heat or power supply suspected); the installer has since learned to watch temperatures and to keep its log on the drive |
| Debug port and its client | works in QEMU, on a desktop (`--headless … --debug-port`) and from another PC on the same network against the real PC |
| Tests | `cargo test`: 32 unit tests, 19 UI tests (flow, safety, fuzzed input, secrets, a hot PC, steps side by side, a processor macOS will not start on); `e2e.py` for the whole thing in QEMU, with a bystander drive, two starts of the installed system and a stop test |
| Beside other systems, start over, log on the stick, blank USB | seen in QEMU (2026-12-19/20, `e2e-beside.py`): the beside question on a drive with an ESP, a Linux partition and free space; an install stopped during the download, then Start over: the old table, sector 0, both old partitions and a bystander drive byte for byte the same and our partitions gone; the same on a blank drive; the two power-cut states (cut between the two table writes, cut after the final table before the loader got its name) each offered Start over and came out clean; the log (stopped, poweroff) on the stick without the password. The firmware entry: at the end of an installation an entry "Anathema" is added (or the one already there for the partition reused, with its number and place), made the next start, and put at the END of the firmware's boot order, so the PC keeps starting what it always did and its boot menu lists macOS. No other entry is moved, rewritten or removed. The order is left alone when there is none, when nothing in it names another system's loader file (the old system then starts through the firmware's fallback or its own entry for the drive, and ours could end up before that), or when the firmware refuses the write; the Done screen then says that macOS may be missing from the menu. Start over and erasing a drive take our own entry out again. Seen with OVMF on real firmware variables, the step run alone on a small drive (`installer/examples/boot_entry.rs`): see the pull request for what was run. Not seen on a real PC. Not yet seen: a beside install all the way to the login window (it needs about 75 GB of sparse disk at its peak), a blank-USB install, a real PC |
| The page of a drive: empty space, replacing or deleting partitions, the whole drive, the size of macOS ([the rules](docs/partition-rules.md)) | tested on image files (every write cut short, damaged and odd tables, `sgdisk -v`) and with the simulated PC; not yet seen in a VM |
| Not done | shrinking or moving other systems' partitions; carrying on after a power cut; the UI surviving its own crash; `image/build.sh` run from an empty folder |

Every one of these installations was made with a test image: the translator's runtime objects were built on
Linux and accepted with the core's `--allow-dev-rt` (see "Build the image"). This table is changed only by what
was run and seen.

## The whole thing in QEMU

```sh
tools/m27/gui/e2e.py anathema-installer.img target.raw --license-sha256 HEX --out /path/to/results
tools/m27/gui/e2e.py anathema-installer.img target.raw --license-sha256 HEX --out /path/to/results2 --stop-test
```

The first boots the stick image, clicks through the installer by the labels on its screen (through the debug
port, which it switches on in its copy of the stick), waits for "Done", then starts the installed disk twice,
typing the password at the login window each time. A second drive is attached during the installation and must
come out unchanged. The second run stops the installation during the download and checks what the installer says
and that the other drive was left alone. "Desktop" in the results means that the Dock
is on the screen (`desktop_s`; `menu_bar_s` is the menu bar, which can come later); a system with Remote Login on is asked
over ssh as well. `python3 tools/m27/gui/test_e2e.py` tests how pictures are read. `--license-sha256` is the digest of Apple's license as the installer
shows it: giving it says that you read that text and accept it; any other text stops the run. Needs KVM, OVMF and
mtools; about 50 GB of disk while it runs.

## Try the UI on a desktop

```sh
cd tools/m27/gui
cargo build
# every screen and state as PNG files, no display needed
target/debug/anathema-installer --shots /path/to/shots --size 1920x1080
# the installer with no screen, driven through the debug port
target/debug/anathema-installer --headless 1280x800 --sim net=wifi,speed=60 --debug-port 127.0.0.1:7000 &
./anathema-installer-debug state
./anathema-installer-debug click Begin
./anathema-installer-debug shot /path/to/now.png
cargo test
```

`--sim` takes a scenario: `net=wired|wifi|nodhcp|blocked|nodns|b43|wl|none`, `disks=none`, `speed=N` (how many
times faster than real the fake core replays), `fail=catalog|download|aot|…`, `weak`, `newcpu` (an Intel processor the macOS kernel does not know), `battery`, `leak`, and drive layouts `room` (a Windows PC with 220 GiB free), `unfinished` (a second drive holding our half-made layout), `damaged` (a second drive holding a finished installation whose boot partition cannot be read), `unrecognised` (a second drive full of data that nothing recognises), `blankusb` (adds an empty 128 GB USB drive), `nostick` (the installer cannot find its own stick to save the log on).

The fake core (`installer/src/bin/anathema-fake-core.rs`) takes the real core's commands and replays event
streams recorded from real runs (`fakecore/*.rec`, made by `fakecore/make-recordings.py`). Its licence text,
limitation list and sample PC are the shared mock's (`apps/shared/mock`).

## The debug port

Off unless the PC is started with `anathema.debug=PORT,TOKEN` or `anathema.debug=IP:PORT,TOKEN` on the kernel
command line (for a USB stick: a line in `anathema/cmdline.txt`; for PXE: the command line put into the EFI file
with `image/mkefi.py --in … --add-cmdline …`). The token is a word of your own choosing, at least 8 characters;
without one the port stays shut. Nothing in the UI can switch it on, and the menu bar says when it is on.

```sh
export ANATHEMA_DEBUG_TOKEN=the-token-you-chose
./anathema-installer-debug --host 192.168.1.50 --port 7000 state
```

**Security, plainly:** it is plain TCP without encryption, meant for a lab network. A client must give the
token before anything else; three wrong tries close the connection. The token is never shown on screen and is
cut out of logs and of the kernel command line the port reports, but it crosses the network in the clear, so
anyone who can listen there can learn it, and whoever has it can watch the installation and click in it,
including the button that erases a drive. The port answers only private, link-local and loopback addresses. It
never hands out a password: password fields are painted over in its screenshots (also when the user chose to
show them on their own screen), typed input is not echoed, and logs and events are scrubbed of every password
and Wi-Fi key the installer was given. Do not use it on a network you do not control.

The protocol (one JSON object per line) is in [DESIGN.md](DESIGN.md#9-the-debug-port); the client is
`anathema-installer-debug` (Python, standard library only).

## Build the image

```sh
tools/m27/gui/image/build.sh /path/to/work --bundle anathema-beta1-linux-x86_64.tar.gz [--dev-rt]
```

Fetches Buildroot and everything else pinned by hash, builds the kernel, the base system, our programs (static,
musl) and the UEFI stub, and writes `anathema-installer.efi` (USB and PXE use the same file) and
`anathema-installer.img` (the USB stick: write it with any image writer). The work folder needs about 15 GB and
must not be in RAM. `image/mkefi.py --in FILE --show` says what a finished file carries.

`--dev-rt` marks a **test image**: the translator's runtime objects are built here on Linux instead of being
the pinned macOS-built set, so the image carries `/etc/anathema/dev-rt` and the installer passes
`--allow-dev-rt` to the core, which relaxes the core's check of those objects (it still warns). A release image
must instead carry the pinned `rt` folder with its `rt.manifest` and no marker; nothing else differs.

**Safe mode**, for a PC that freezes while the installer starts or shows nothing: from a USB drive, press **S**
when the line "Starting the Anathema installer… (press S now for safe mode)" shows, in the second and a half it
stays. Over the network, serve `anathema-installer-safe.efi` instead. Both add the kernel arguments
`i8042.nopnp i8042.reset pcie_aspm=off nvme_core.default_ps_max_latency_us=0` (a keyboard controller the firmware
describes wrongly, PCIe power saving that hangs a device, an NVMe drive that does not wake from its deepest
sleep); more can be put in `anathema/cmdline.txt` on the USB drive, or into a file with
`image/mkefi.py --in … --add-cmdline …`. If the screen stays dark all the same, the installer says why on the
text console and the first serial port (115200 baud), and what to do.

**Other start-up parameters** (same places): `anathema.debug=PORT,TOKEN` (the debug port, below),
`anathema.jobs=N` (at most N translation jobs: slower, cooler), `anathema.keyboard=LAYOUT`,
`anathema.shell` (a root shell on the second console, Ctrl+Alt+F2).

So far the steps of `build.sh` were run one by one by hand while it was written; the script as a whole has not
been run from an empty folder yet.

## Layout

```
installer/                 the program (Rust): UI, orchestration, real-PC platform, debug port, fake core, tests
stub/                      the UEFI program that carries kernel, initramfs and command line (one file for USB and PXE)
fakecore/                  recorded event streams and the script that makes them
image/                     the boot image: Buildroot external tree, kernel fragments, the Ubuntu reference,
                           firmware selection and its check, mkefi.py, mkimage.py, build.sh
anathema-installer-debug   the debug port's client
```
