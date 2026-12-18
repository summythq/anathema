# Anathema m27 beta archive (26C5056a)

> [!WARNING]
> These are historical beta notes. Rebuild older sticks for the [keyboard privacy fix](../../../ARCHITECTURE.md#security-limitations). Use the [26C62 tester guide](../../../docs/install.md) and [current hardware reports](../../../docs/hardware.md) for new tests.

The first public build of the 27.3 pipeline. You build your own install stick from your own Apple media. It boots
macOS 27.3 (26C5056a) on an x86_64 machine with Anathema's own UEFI loader, and it can install itself onto an
internal disk.

## Status

At the time of this beta test, the team had only run this image in QEMU/KVM.


What works in QEMU (2026-12-07, release candidate `stick-final`):

- The stick boots 27.3 to the desktop (this release candidate logged in by itself; builds now stop at the login window, autologin is a test-only option): WindowServer, Dock, Finder, SystemUIServer, wallpaper.
- The USB keyboard and a USB mouse work (IOUSBHostHIDDevice + IOHIDEventDriver in the kernel collection).
- The installer app on the stick lists internal disks (it was tested with an NVMe disk), erases the one you
  confirm, copies the system, sets up the EFI partition, and the installed disk then boots on its own without the
  stick.
- Apple software update is turned off. Apple's updates are arm64 and would overwrite the recompiled system, so
  Anathema ships its own updates.

Loader fixes for real PCs (2026-12-08, ported from the community pull requests on `main`; each was written and
tested by its author on the 27.2 loader, and here they pass the loader tests and one QEMU boot on an Intel host, so
on 27.3 they are **untested on real hardware**):

- A framebuffer above 4 GB is passed to the kernel (boards with Resizable BAR on, some AMD laptops). Before, the
  screen stayed on the loader's last text. The loader's own colour bands stay off in that case.
- `serial=` is left out of the kernel command line when the PC has no COM1 port, so boot text keeps drawing on
  screen instead of freezing after "kdp_core zlib memory".
- COM1 is set to 115200 8n1 by the loader, and a stuck port is given up on instead of hanging the boot.
- AMD Zen 5 and other multi-core AMD CPUs: two more CPU topology patches against a divide by zero.
- The measured APIC timer speed is passed as the bus frequency instead of a fixed 100 MHz.
- xHCI controllers that offer a single MSI vector use the legacy interrupt pin.
- Intel: CR0.WP is cleared before the kernel is copied (HP ProDesk, i5-9500T), plus progress bands after
  `exit_boot_services`.
- Kernel collection: reserved vtable slots are filled from the parent class, and personalities that wait for an
  Apple SMC can be left out (`kcbuild.py --drop-personality`).
- Boot report for PCs with no serial port: put an empty file `\anathema\xreport` on the stick's EFI partition, and
  after a kernel panic the PC restarts and the next start writes `\anathema\report.txt` (how far the kernel got,
  the panic text, the last log lines). See `docs/boot-report.md`. On 27.3 the report itself was
  tested in emulated boots, and a normal boot with it was checked in QEMU: **untested on real hardware**.

Known issues:

- Privacy permissions (TCC) are attributed approximately: a program's grant covers what it launches, a spawn cannot
  disclaim that, and app extensions and XPC services need their own grant instead of their app's.
- A job started with `launchctl submit` or as a LaunchAgent that runs a granted tool is attributed to the tool itself,
  so it uses the tool's grant. Likely the same on a real Mac; not verified.
- A program that execs a granted tool in place (same process) is likewise attributed to the tool if launchd started
  that process. Likely the same on a real Mac; not verified.
- Security: nothing is sandboxed. Extensions under `/System` (root-writable on Anathema, not a protected volume)
  skip the sandbox-container check (fix273pk). App extensions from anywhere else are still refused, so they do not work.
- Keyboard Setup Assistant is turned off (it popped up for every PC keyboard), so the keyboard type stays ANSI. If
  your keyboard is ISO or JIS, some keys may be swapped.
- The menu bar is not there yet (MenuBarAgent work is separate).
- The wallpaper sometimes comes up as 27's default instead of the one you chose.
- Login is with the account password at the login window; autologin is a test-only build option (`M27_AUTOLOGIN=1`). The first unlock can take about two minutes (see the Dell report in PROGRESS.md).
- Use a USB keyboard and mouse. PS/2 ports have no driver (Apple never shipped one). USB works through Apple's
  generic xHCI driver, which matches any xHCI controller by PCI class, so AMD and Intel chipsets should both work,
  but only QEMU's xHCI has been tried.
- QEMU's usb-tablet moves the pointer and clicks from the monitor's `mouse_button` command arrive, but button
  events sent over QMP `input-send-event` get lost. A relative USB mouse (`-device usb-mouse`) is the simple choice.
- In QEMU, moving the mouse doesn't wake a sleeping display (it looks like a frozen frame). Press a key. The
  installer keeps the display awake while it copies.
- The installer app was clicked through in QEMU with a USB mouse: the six warnings, picking the disk, typing its id,
  the final erase alert, then the copy to DONE. The disk it installed boots on its own (NVMe, desktop in about 9 min).
  In QEMU the copy takes about an hour. On real hardware it should be faster.
- If the installer lists no disk, check that SATA is set to AHCI in your firmware. RAID / Intel RST mode hides SATA
  disks from macOS. NVMe disks show up either way.
- The installer can't be cancelled once the copy starts. Leave it running until it says Done.
- No networking by default. Building with `M27_NET=1` adds Ethernet: virtio-net (Apple's own AppleVirtIO, for
  QEMU/KVM and Proxmox VMs: DHCP, HTTPS and about 30 MB/s in QEMU; the same kext also gives VMs sound through
  virtio-sound and extra disks through virtio-blk, both tested in QEMU, while virtio keyboard and tablet attach
  but get no input driver, so keep USB input), VMware vmxnet3, Realtek RTL8125-8127,
  Aquantia AQC107/AQC113, Broadcom 57762-57766, USB CDC-ECM dongles and ASIX AX88772/AX88178 USB adapters. In QEMU
  both vmxnet3 and a USB CDC-ECM device get a DHCP address and the internet works: name lookups, ping, TCP, HTTP and
  HTTPS. A USB adapter plugged in after boot can take up to 30 seconds to come up. Onboard Realtek RTL8111/8168 and
  Intel I219, which Apple has no driver for, get the open-source RealtekRTL8111 and IntelMausiEthernet drivers
  (GPLv2, by Laura Müller). The Realtek, Intel, Aquantia, Broadcom and ASIX drivers are untested on real hardware.
- No sound by default, and no onboard audio at all: Apple has no x86 driver for HD Audio codecs (Realtek ALC and
  HDMI/DP audio). Building with `M27_AUDIO=1` adds USB Audio class devices (USB headsets, DACs, audio interfaces). In
  QEMU a USB audio device plays system sounds. Untested on real hardware.
- No Wi-Fi on PCs. The only x86 Wi-Fi driver left in macOS 27 is for Apple's own BCM4378 module.
- macOS uses only the first 15 ports of each USB controller. Intel boards list their USB 2 ports first, so every
  socket should still work but USB 3 sockets past port 15 may run at USB 2 speed. In QEMU keep `qemu-xhci` at
  `p2=8,p3=8` or fewer: with more ports the USB 2 ports fall past 15 and the keyboard and mouse vanish.

## What you need

- **An Apple Silicon Mac on macOS 27.3 (26C5056a) exactly**, with Rosetta, Xcode, Homebrew `openssl@3`, python3,
  zstd, and Rust >= 1.88 from rustup with the `x86_64-unknown-uefi` target. The 27.3 system is built from this
  Mac's own system.
- **A Linux box with QEMU/KVM** you can reach over ssh, about 70 GB free, for the install step. It needs
  qemu-system-x86_64, OVMF, socat, pnmtopng and zstd. Tell the pipeline where it is with `DEB` (ssh host),
  `DEBDIR` (its work dir) and `DEBM27` (where the install helper lives). The defaults are the maintainer's own box,
  so you must set these.
- **Apple's installers**, fetched by `fetch_apple.py` from Apple's own servers. It shows you Apple's license and
  downloads only after you type `AGREE`. Note: 27.3 is a beta, so its license is Apple's pre-release seed agreement
  (confidential beta software). Read it.
- **KDKs** 26C5056a and 25G342, and 26B131 for the install helper's boot stick. They come from the dortania
  mirror and are never redistributed. `anathema-media kdk fetch 26C5056a` (and `25G342`) downloads and checks the
  pinned ones. 26B131 isn't pinned yet: download `Kernel_Debug_Kit_27.2.1_build_26B131.dmg` from dortania's
  KdkSupportPkg release `26B131` yourself.
- **About 100 GB free** on the Mac: the Tahoe installer (18 GB), the KDKs (4 GB), and about 42 GB for the build.
- **A USB stick of 64 GB or more** (the image is about 36.5 GB, written 1:1), and an internal disk of 64 GB or more
  to install onto.

Nothing Apple is in the repo or in any download from us. Each user builds their own stick. That is why there is no
ready-made image.

## How

Get the code with a full `git clone -b m27-273 https://github.com/summythq/anathema` (not a shallow clone or a zip
download: `mk_helper_stick.sh` reads older commits from the git history).

0. One-time setup. Build the media tool: `cargo build --release -p anathema-media` (it lands in
   `target/release/anathema-media`). Put each KDK under `$WORK/kdk/k_<build>/kdk_files`, for example
   `target/release/anathema-media kdk extract 26B131.dmg $WORK/kdk/k_26B131/kdk_files` (extract writes `System/`
   straight into the directory you give it, so name the `kdk_files` level). Build the install helper from your own Tahoe
   26.7.3 (25G342) installer: `pipeline/mk_helper_mac.sh ws_inst.img` on the Mac (it applies the anathema edits
   that `pipeline/debian/mk_helper.sh` can't, since Linux has no APFS writer), then copy `ws_inst.img` into
   `$DEBM27` on the QEMU box. It also needs `stick_inst.img`, the boot stick for that helper: `pipeline/mk_helper_stick.sh
   stick_inst.img ws_inst.img` builds it (it reads the helper's boot UUID from `ws_inst.img`) and needs the KDKs
   26B131 and 26C5056a besides 25G342 under `$WORK/kdk`. Copy it to `$DEBM27` next to `ws_inst.img`. Booted in QEMU
   with the helper, it reaches the helper's boot hook; the full step 80 run with the new stick has not been done.
   `pipeline/README.md` has the details and the full list of settings.
1. `tools/m27/r273/pipeline/run.sh` builds the target and its boot files (steps 00-90, several hours). At the end
   it prints the account name and password it generated for you. They are also in `$WORK/credentials`.
2. `usb/build_stick.sh` turns the target into the stick image. It runs the fix-usb pass in a QEMU VM, then
   `usb/make_stick.sh`. See `usb/README.md` for its arguments.
3. `sudo usb/write_stick.sh stick.img /dev/sdX --model "<model>" --size-gb <N>` writes it. It refuses unless the
   device is a USB disk with that model and size, nothing on it is mounted, and you type the device name.
   **This erases the stick.**
4. Boot the PC from the stick. The installer opens by itself. It names the disk it will erase and asks you to type
   its id and confirm. **This erases that disk.** When it says done, restart without the stick.

## Reporting hardware

If you boot on a real PC, the most useful thing to send is the list of PCI devices and the driver each one got.
Open Terminal on the booted system and run:

```
ioreg -r -c IOPCIDevice -l -w0 | grep -E '\+-o |"(vendor-id|device-id|subsystem-vendor-id|subsystem-id|class-code|revision-id)" = <' > ~/Desktop/pci.txt
```

The filter keeps only device names, PCI ids and driver names, so the file has no MAC addresses or serial
numbers. Say what worked and what didn't (Ethernet, USB ports, sleep), and attach `pci.txt`.

## Next

- Building without a Mac (Linux and Windows hosts). The pieces exist (portable signing, export lists, APFS
  ownership, GPT tools) but aren't wired into one run yet.
- Real hardware reports.
- Building the root from Apple's installer instead of the host Mac's own system, so the Mac doesn't have to be on
  27.3.
