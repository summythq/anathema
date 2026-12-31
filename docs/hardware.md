# Hardware compatibility

## What works, in short

For the installer 0.1.3 (beta). Problems and what to try are in [troubleshooting](troubleshooting.md).

- **Processor:** Intel from the 4th to the 10th generation works best. AMD Ryzen is experimental. 11th to 14th generation Intel chips have new start code in 0.1.3, tried only with simulated processors in virtual machines, not on a real PC. Low-power Pentium, Celeron and Atom chips most likely stop while macOS starts.
- **BIOS:** if Windows on the PC uses BitLocker, save its recovery key first (Windows can ask for it afterwards). Then: UEFI, Secure Boot off, Resize BAR off.
- **Graphics:** not accelerated on most PCs. The drivers that draw with the graphics card are in development and not in this installer.
- **Network:** use an Ethernet cable. Built-in Wi-Fi is [new](#wi-fi-cards): slow and for some cards only. Earlier builds of the drivers have joined networks on real PCs; the 0.1.3 build has not run on one. Realtek 2.5 Gbit Ethernet (RTL8125) has a new driver in 0.1.3. We have seen it work on one real PC, at 1 Gbit. If yours doesn't work, use another network adapter and tell us.
- **Laptops:** drivers for many built-in laptop keyboards and touchpads are included. We have tried this version's drivers only on simulated laptops, so keep a USB keyboard and mouse ready.

## Wi-Fi cards

Marked "New", slow (at most 54 Mbit/s on paper: no 802.11n or faster, no 6 GHz). The firmware is not in the installer: it shows the maker's licence and downloads the files on your PC after a yes. After a no, macOS works and Wi-Fi stays off. The driver is installed only on a PC that has one of these cards during the installation: after adding a card, or moving the drive to another PC, install again. A hidden network does not come back by itself after its access point was away for about a minute; opening the Wi-Fi settings brings it back.

| Cards | Driver | State | What we know |
| --- | --- | --- | --- |
| Intel AC 9260, 9560, AX200, AX201, AX203, AX210, AX211 | AnxWiFi80211 | Joined on a real PC with an earlier build (9462) | Earlier versions: one Intel 9462 joined a network on a real PC, and one AX201 in a virtual machine joined a WPA2 network from System Settings at 12 to 15 Mbit/s. The other cards only on models. |
| MediaTek MT7921, MT7922 (AMD RZ608, RZ616) | AnxWiFi80211 | Joined on a real PC with an earlier build (MT7921) | MT7922 on a model only. |
| Qualcomm WCN6855, QCA6390 | AnxWiFi80211 | Tried on a model only | |
| Realtek RTL8852CE | AnxWiFi80211 | Joined on a real PC with an earlier build | |
| Intel cards older than the AC 9260, Realtek RTL8851BE, 8852AE, 8852BE, 8922AE | none | Not supported | The hardware check says so. |

If macOS stops while it starts since you have such a card in the PC, open `anathema\xargs.txt` on the boot partition and add a space and `anx_off=io80211` at the end of its one line: it turns the Wi-Fi driver off.

## Real PCs, December 20 to 23, 2026

These are reports from testers, mostly not repeated by us. They used different builds, so a result holds for that build. "Desktop" means macOS 27.3 showed its desktop.

| PC | Result | What didn't work, or what it took |
| --- | --- | --- |
| Gigabyte B550I board, AMD, beside Windows | Desktop | Resize BAR off. One screen (with two, the PC restarts while macOS starts). RTL8125B Ethernet only with a newer driver. |
| B550 board, Ryzen 5 5500, RTX 3050 6GB | Booted | Safari froze when "Adaptive Dark Mode" was tried. |
| A520 board, Ryzen 3 4100, Radeon 550 | Desktop | Resize BAR and Above 4G Decoding off. Ethernet, front audio and 1080p video worked. |
| Intel i9-10900, RTX 2070 Super, beside Windows | Desktop, installed in 12 minutes | One screen. Disk images don't open. |
| Intel i9-9900K, Gigabyte AORUS Pro Wifi, UHD 630 | Desktop | 0.1.1. Sound and wired network worked. |
| Intel NUC8 | Desktop | With 0.1.0 the PC then started Anathema instead of the other system. |
| Dell XPS 8700, beside Linux | Desktop | Installed with a candidate of 0.1.2. Needed a fix for a black screen after the start menu, which is in the released 0.1.2. The picture stays at 800 by 600. |
| HP laptop from 2017, beside Windows | Desktop | 0.1.1. Built-in keyboard and touchpad dead, USB keyboard works. White wallpaper. |
| ASUS Vivobook M513UA, Ryzen 5 5500U | Booted | No keyboard or touchpad. |
| Lenovo ThinkPad T14s Gen 2 AMD, Ryzen 7 PRO 5850U | Desktop | Keyboard and trackpad dead. |
| MacBook Pro 2019 (16 inch) | Booted from USB | Needs a changed loader for the T2 chip: not in 0.1.2, but in 0.1.3. |
| HP 14 inch laptop, Core 3 100U (Raptor Lake) | Login window and desktop with local builds | Needs loader and driver changes that are not released. |
| ASUS ROG Flow X13 | Start menu only | 19 of 19 starts went to Linux. macOS was not installed. |
| Acer Nitro ANV15-51, i5-13400H | Stops when the loader hands over | |
| Dell PC with a 12th generation Intel processor | Stops when the loader hands over | |
| Lenovo Legion Pro 7, Ryzen 9 9955HX3D | Stops with a kernel panic | |
| HP Pavilion x360 11-ab047TU, Pentium N3710 | Installs, then stops while macOS starts | |

Some people reported that macOS stopped with Resize BAR on and started with it off.

## Earlier tests and device notes

The rest of this page is about developer builds made with the pipeline in `tools/m27`, not the installer. It was written before the installer was released. Check the [progress table](../PROGRESS.md#where-it-stands) for newer results.

## How status is judged

Each machine is judged in three stages. A later stage only counts if the earlier ones pass.

| Stage | Question | Passes when |
| --- | --- | --- |
| Loader | Does `anathema-xboot` start and hand over to the kernel? | The loader gets through its setup and the kernel starts printing. |
| Kernel | Does the macOS 27.3 kernel stay up and bring up userspace? | The kernel does not panic or hang, the root mounts and launchd starts. |
| Desktop | Does WindowServer draw a desktop? | A login session reaches the desktop with the Dock and Finder. |

On top of that, each device class (storage, USB, network, graphics, audio, Wi-Fi) gets its own row in the [device section](#devices), because a machine can boot and still have no network.

## Tested machines

| Test | What the tester saw | What remains open |
| --- | --- | --- |
| ThinkPad P1 Gen 7, Core Ultra 7 165H | [Local build](../tools/m27/p1/README.md) reached Finder on the existing installation at 3840 × 2400 with the boot framebuffer. USB HID and RTL8153 traffic on 00:14.0. | Fresh install, traffic on 00:0d.0 and system suspend remain unverified. The Sensel touchpad delivered no input in earlier physical testing. |
| QEMU/KVM, 26C5056a | The single-CPU `full5` run showed Finder, wallpaper, menu bar and Dock icons. [Later tests](../PROGRESS.md#2026-12-13) reached the desktop with two and four CPUs. | One of three early four-CPU runs hit an IPI timeout. Record both the VM configuration and kernel arguments. |
| QEMU/KVM, [26C62](../PROGRESS.md#2026-12-15) | A 27-only Linux build using KDK 26C60 showed Finder, Dock and the menu bar clock with four CPUs. | Individual applications and physical devices need separate tests. |
| Dell OptiPlex 9020, i5-4570, HD 4600, 16 GB | After the early `pmap_recycle_page` panic, a later 27.3 image on internal SATA reached password login, desktop and the installer agreement. USB keyboard and mouse worked on the tested ports. | The image used an older root and kext collection, one core and software graphics. Retest with the 27-only image. |
| HP ProDesk 400 G5, Coffee Lake, UHD 630 | [Recovery report #57](https://github.com/summythq/anathema/pull/57) covers USB input, Ethernet, multiple cores and partial Metal. | The 27.3 desktop and installer require separate tests. |
| Ryzen 5 5500, BIOSTAR A520MHP, [online USB #134](https://github.com/summythq/anathema/pull/134) | The 26C5056a Linux installer booted in UEFI mode. The hardware check reported 31.2 GB of RAM. Wired Ethernet reached Apple over HTTPS and the 27.3 license preview returned to the menu. | The [bundled compatibility table](https://github.com/summythq/anathema/blob/8b13168b541ddfb2ff9c352060b411e0fc1ab288/crates/anathema-core/data/compat.json) flags Ethernet controller `10ec:8168` as unsupported. The run did not test installation, macOS boot or the optional AnathemaRE driver. |
| Ryzen 5 5500, BIOSTAR A520MHP, [UEFI inventory #280](https://github.com/summythq/anathema/pull/280) | An inventory-only build of xboot saved and read back the USB report. All 34 PCI addresses and device IDs, four xHCI controllers and both USB devices matched the Windows inventory. UEFI saw the stick on port 9 and the keyboard on port 10 of `02:00.0`. | The test ended before kernel loading. It did not exercise macOS drivers or verify unused USB ports. |
| Ryzen 5 5500, BIOSTAR A520MHP, local partition-only installer | The 75 GB SATA partition matched the repaired 26C5056a image by SHA-256. After a UEFI console panic, the tester booted with a patched USB loader and reached [Finder, Dock, Terminal, Activity Monitor and Calculator](../PROGRESS.md#2026-12-17). | This run used `cpus=1` and a local backport of the console fallback from `4d5fa89` to the #134 loader. Multicore, Metal, macOS networking, audio and the 26C62 release remain unverified on this board. |
| Ryzen 5 5500, B550, RTX 3050 | An early 27.2 run failed to spawn WindowServer. Later, WindowServer ran for about 90 seconds before exiting. The RTX 3050 test also logged a framebuffer registration failure (hub #534). | A desktop on the current 27-only image remains unverified. |
| Ryzen 5 5500, Gigabyte B550 EAGLE WIFI6, beta1 USB | xboot detected 12 threads and three xHCI controllers, then panicked writing to the UEFI console while logging an SSDT (hub #787). | This run stopped before kernel handoff. It is separate from the earlier WindowServer report. |

### If xboot stops while printing ACPI tables

Record the exact panic and loader revision. `Failed to write to stdout` identifies a console write failure. The last ACPI table name alone cannot diagnose a bad table. The [console fallback branch](https://github.com/summythq/anathema/commit/4d5fa89823e4a21a02cb996054ae9d71e4209db9) addresses that failure. A retest on this B550 board is still needed.

[PR #157](https://github.com/summythq/anathema/pull/157) fixed a separate issue on `main`. [xboot](../crates/anathema-xboot/src/main.rs) saves firmware copies in `\anathema\firmware-acpi` and loads overrides from `\anathema\acpi`. Older sticks may have firmware copies mixed with intentional overrides. Check their origin before reusing them.

## Devices

### SATA (AHCI and RAID mode)

The Dell exposed its Intel SATA controller in RAID mode (`8086:2822`). The driver for it also takes the RAID mode IDs of Intel's 4th to 11th generation chipsets that Linux or FreeBSD drives as plain AHCI (`INTEL_RAID_IDS` in `crates/anathema-core/src/kc.rs`); of those, only `8086:2822` has run on a real PC. That result does not establish support for arbitrary RAID controllers or arrays.

**Drives joined in a real RAID** (Intel RST and others; a mirror, a stripe or an SSD cache) aren't supported: don't use them in macOS. macOS sees each member as a drive of its own. Until 0.1.2 it mounted the volumes on both halves of a mirror by itself and changed them, so the halves no longer matched (measured in a VM). `AnathemaDriveGuard` now looks for the RAID's mark and has macOS leave such a drive alone. You can still mount a volume of it yourself, in Disk Utility or with `diskutil mount`, and erase it: that breaks the RAID. The drive that macOS starts from is exempt. A mark that the guard doesn't know isn't noticed. The boot argument `andriveguard=0` switches it off.

**A drive that left its RAID long ago** can still carry the old mark. Its volumes then don't appear in Finder by themselves, but Disk Utility lists them in grey. Select the volume and click Mount, or use `diskutil list` and `diskutil mount diskXsY`. This is needed again after every start and every time the drive is plugged in. Do it only if you're sure that the drive isn't part of a RAID any more. Nothing on it is damaged. Don't reset the drive in the RAID's own setup just to get rid of the mark: that can erase it, so copy your files first.

**An NVMe drive that isn't there** may be hidden behind the SATA controller (RAID mode, "Intel RST with Optane") or behind VMD, from about the 6th generation of Core on. macOS has no driver for either. The drive isn't damaged. Switching to AHCI in the PC's settings makes it visible, but Windows may not start any more after that unless it was prepared for the change.

### USB (xHCI)

The Dell controller (`8086:8c31`) logged a 15-port limit. Try another physical port and record which ones work. Check whether the image includes [AnathemaUSBMap](../tools/m27/kext/AnathemaUSBMap/) before comparing logs.

### Ethernet

On Linux, [portable step 70](../tools/m27/r273/pipeline/70-stick-portable.sh) needs `M27_KEXT_LINUX=1` and the SDK kernel headers to build the network drivers. Set `M27_NET=1` to include networking. The table lists portable builder options. Check the actual collection before comparing hardware reports.

| Controller family | Included with networking or additional flag |
| --- | --- |
| Intel 82540EM, 82574L, I217 through I219, I210 and I350 | [AnathemaEM](../tools/m27/kext/AnathemaEM/) by default. `M27_NET_GBE=1` selects the older [AnathemaGbE](../tools/m27/drivers/handoff/ethernet.md) for its smaller set of chips. |
| Broadcom BCM57765 family and Aquantia AQC107/AQC113 | AnathemaBGE and AnathemaAQ by default |
| Intel I225/I226 or 82599/X540/X550 | `M27_NET_IGC=1` or `M27_NET_IX=1`, respectively |
| Realtek RTL8111/8168 | `M27_NET_RE=1` |
| Realtek RTL8125A/B/BP/D, RTL8126 or Killer E3000 | none on a stick you build yourself, it's in by default; a published installer has it only if its release carries `AnathemaRGE.kext` (AnathemaRGE; one real RTL8125B board: link at 1 Gbit, about 31 MB without an error, by aiyan's side's reading of its report; 2.5 Gbit and the other chips only ran in QEMU or not at all, please [test it](ethernet-test.md)); `M27_NET_RGE=0` leaves it out |
| Atheros AR816x/817x or Marvell Yukon-2 | `M27_NET_ALC=1` or `M27_NET_MSK=1`, respectively |
| USB ASIX AX88179 or Realtek RTL8153/8156 | `M27_NET_AXEN=1` or `M27_NET_URE=1`, respectively |

The Dell's older image lacked the project driver for its I217-LM. That controller still needs a physical test. See the [QEMU device notes](qemu-patches.md) for the scope of emulation.

### Graphics

The Dell used the firmware framebuffer with software compositing. Seeing the desktop or a moving cursor does not establish Metal acceleration. Report the GPU model, active output and any acceleration test separately. See the [iGPU notes](../tools/m27/drivers/IGPU.md).

### Audio (HDA)

Set `M27_HDA=1` in step 70 to include [AnathemaHDA](../tools/m27/kext/AnathemaHDA/README.md). Tests used a QEMU model of the Realtek ALC1220. The driver received input samples, but [applications recorded silence](../PROGRESS.md#2026-12-15). Report the codec, jack, audible output and application recording separately.

### Wi-Fi and Bluetooth

With `M27_NET=1`, choose `M27_WIFI=native` for a macOS Wi-Fi interface or `M27_WIFI=intel` for an Ethernet interface over the radio. The [drivers](../tools/m27/kext/AnxWiFi80211/README.md) share chip code. Firmware is embedded at build time. Keep real network passwords out of images and boot arguments.

- Intel includes the AX200/201/101/203/210/211 and Wireless-AC 9260/9560/9462/9461 families.
- Portable step 70 adds MediaTek MT7921/MT7922 with `M27_WIFI_MT76=1` and Qualcomm WCN6855/QCA6390 with `M27_WIFI_QWX=1`, Realtek RTL8852CE with `M27_WIFI_RTW89=1`.

The [reported tests](../PROGRESS.md#2026-12-15) used emulated cards. Physical radios, Bluetooth pairing and 6 GHz require separate verification.

### Laptops and sleep

Drivers for many built-in laptop keyboards and touchpads are included. We have tried this version's drivers only on simulated laptops, so keep a USB keyboard and mouse ready. The drivers cover PS/2 and HID over I2C (Intel, AMD). Two-finger scrolling depends on the touchpad's mouse mode, and there are no gestures. If one stays dead, send the lines of `ioreg -l -w0 | grep -E 'Anathema(PS2|I2CHID|AMDGPIO) state'`.

Portable step 70 offers `M27_LAPTOP=1` for battery, lid and backlight. The [platform tests](../tools/m27/drivers/PLATFORM.md) used QEMU models for battery, AC power, lid events, PS/2 typing and I2C touchpad input. In S3 tests, opening the lid woke the guest. Closing it did not trigger sleep. Record the display driver and wake source.

### CPU

Both [Mac](../tools/m27/r273/pipeline/70-stick.sh) and [portable](../tools/m27/r273/pipeline/70-stick-portable.sh) step 70 default to `cpus=1`. Set `M27_CPUS=0` at build time to omit the limit. The [QEMU launcher](../tools/m27/r273/pipeline/debian/vm.sh) takes `SMP` separately and defaults to one processor. Record the guest's active CPU count as well as both settings.

## Reporting your hardware

Two Discord forum channels exist, for different purposes:

* **`#hardware-support`**: ask for help, for example when your stick does not boot or you are not sure what you are seeing.
* **`#hardware-reports`**: structured reports of how a machine did. Use the button in that forum, which files a GitHub issue for you.

Before testing a PC, you can check which of its devices the boot image has a driver for: put an empty `\anathema\xhwdump` on the stick (the loader then writes `\anathema\hwdump.txt`), or run `tools/hwprobe/hwprobe.sh` from a Linux live USB, and attach that file to the report. See [driver coverage](driver-coverage.md).

Run `cargo run -p anathema-test -- hwinfo` on the PC you tested for a hardware summary. If you have a [warm-reset report](boot-report.md#use-it) from that PC, you can include the saved boot settings and last kernel checkpoint in the same Markdown draft.

```sh
cargo run -p anathema-test -- hwinfo --boot-report report.txt
```

The command prints to the terminal and leaves the file unchanged. The hardware section describes the computer running the command. The previous-boot section comes from the file. Check that it belongs to the right run, especially after a failed save. Fill in the image version and last screen you saw before sharing.

The summary includes only the trial flags, numeric `cpus`, `anfb` and `serial` settings, and a recognized checkpoint or its status. An older report can show **unavailable**. **None set** means the loader recorded no selected numeric options. A checkpoint records a function entry, so it cannot establish that a desktop appeared.

Add the following details.

* System model, firmware version, CPU, RAM, GPU, storage controller mode and USB ports used.
* Commit or image name, build path, boot arguments and last visible milestone. Include a photo for hangs.
* A reviewed [boot report](boot-report.md) if available. Enable `\anathema\xreport` before the test. After a warm reset, start the loader again to save the previous run to `\anathema\report.txt`. Keep the unfiltered `kernel-prev.log` private.

Do not attach Apple files or screenshots that show serial numbers.
