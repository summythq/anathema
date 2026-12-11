# Anathema FAQ

Short answers for people who just found the project. For the technical details, read the [README](README.md).

* [The basics](#the-basics)
* [Trying it](#trying-it)
* [Hardware](#hardware)
* [Trust, safety and legal](#trust-safety-and-legal)
* [Helping](#helping)

## The basics

### What is Anathema?

A research project that boots **macOS 27 on an ordinary PC with its own boot loader**. The loader (`anathema-xboot`, a UEFI application on a USB stick) starts Apple's real Intel macOS 27.3 kernel, gives it a kext collection we link ourselves, and brings up Apple's real userspace on top. It doesn't use OpenCore or Clover.

### What boots today?

**In QEMU (KVM on an Intel Haswell host), a macOS 27.3 desktop.** The kernel, our kext collection, launchd and Apple's real WindowServer start, `loginwindow` logs the test user in, and the desktop draws with a wallpaper, the Dock, Finder and a full menu bar. It also boots at 2 and 4 cores. It is rough: parts of the desktop run on recompiled code, and Dock icons are slow to load.

The [Where it stands section of the README](README.md#where-it-stands) has the exact details and is kept up to date.

### Is it running on real hardware yet?

Not yet, honestly. The first 27.3 test on a real PC (a Dell OptiPlex 9020, Core i5-4570) got the loader through and the kernel running, but the kernel panicked after about 32 seconds, and this is under investigation. The earlier real-hardware test (a Ryzen 5 5500 on 27.2) got the kernel and most daemons up but not WindowServer, and 27.3 has not been tried there. See the [hardware list](docs/hardware.md).

### What doesn't work?

* **Spotlight has no UI.** macOS 27.3 hosts the Spotlight panel in an app that only exists for Apple silicon, so there is no search window.
* **`say` is silent.** Speech synthesis produces empty audio.
* **No Apple Account or iCloud.** The services that need them are switched off.
* **No network on most real NICs.** There is no driver for the Intel Ethernet controllers tried so far. Only QEMU's virtual network card has been seen working.
* **No GPU acceleration, no Wi-Fi or Bluetooth, no sleep.** Drawing is done in software.
* The session locks after about 10 minutes of idle time.

The README lists the rest.

### Is this a Hackintosh?

Close, but built differently. A Hackintosh also runs Intel macOS directly on PC hardware, but it uses a community boot loader such as OpenCore. Anathema has its own loader, written for this project. It patches the kernel and fills in what a Mac's firmware would normally provide (device tree, boot arguments, small stand-ins for pieces like AMFI and the Sandbox policy).

### Which macOS version?

macOS 27.3 (build 26C5056a): the Intel kernel `xnu-13432.61.2`, with Intel kexts from the Tahoe and macOS 27 Kernel Debug Kits, and the x86_64 recovery environment (BaseSystem). The project moved from 27.2 to 27.3 on 2026-12-06.

### What is the current blocker?

On real hardware, the kernel panic on the first 27.3 test PC (see above). In QEMU the desktop is up, so the work there is polish: Spotlight, `say`, and moving more of the root from Tahoe stand-ins onto native 27 binaries. See [TODO.md](TODO.md).

### When will it boot to a desktop on a real PC?

There is no date. The kernel has to stay up on real hardware first, then WindowServer, then graphics.

### Will Apple Software Update work?

No, and that is on purpose. Software Update is blocked. Updates will only come from Anathema, which ships each one itself, because an Apple update would replace files this project patched and could stop the machine from booting.

### What happened to the arm64 translation idea?

Anathema started as an attempt to run the *arm64* macOS kernel on a PC by translating its instructions to x86-64. That work is still in the repo as a research track (described in the README). It reaches the point where the kernel tries to start launchd and stops there. The native Intel path is where the progress is.

### Is it related to Stela?

No. Stela is a separate project. Anathema looked at it only for ideas, contains none of its code, and is not a fork.

## Trying it

### Can I try it on my PC?

Only as a tester, not as a normal user. The stick that boots 27.3 is built with the `r273` pipeline, and the 27.3 stick is not yet what `anathema-setup` produces. Read the [install guide](docs/install.md) for exactly what that involves. Reports from real hardware are very welcome: ask in the Discord `#hardware-support` channel, and see [docs/hardware.md](docs/hardware.md) for how to file one.

### Is there a download?

Not yet. There is no one-click download and no ready-made image. You build the stick yourself with the `r273` pipeline, which needs a Mac that runs macOS 27.3 (build 26C5056a) plus a Linux machine with QEMU/KVM. The pipeline lives in `tools/m27/r273/` on the `m27-273` branch and has not been merged yet.

### Do I need my own copy of macOS?

Not by hand: the repo contains no Apple software. The tools download what they can (such as the Kernel Debug Kits), and the 27.3 root is built from the files of the 27.3 Mac that runs the pipeline. Please don't share Apple files in issues or in the Discord.

### Can I build it on a Mac?

Yes. The loader cross-compiles to UEFI on any machine, including Apple silicon Macs, and the unit tests run there too:

```
cargo build --release -p anathema-xboot --target x86_64-unknown-uefi
cargo test --workspace --exclude anathema-boot
```

`tools/qemu/xrun_esp.sh` boots a stick image in QEMU on macOS or Linux.

## Hardware

### Which CPUs work?

* **Intel**: Haswell to Cascade Lake, tested in QEMU. On real hardware, only one Intel PC (Haswell) has been tried, and its kernel panicked.
* **AMD**: the loader detects it and patches the kernel's CPU identification and timing. It runs on one core only for now on the real PC. In QEMU it also runs on 4 cores.

### Will my GPU / Wi-Fi / Ethernet / sound card work?

Here macOS talks to your real hardware directly, so every device needs a macOS driver (kext). The per-device status is in [docs/hardware.md](docs/hardware.md). In short:

* **Storage and USB**: SATA (including controllers left in RAID mode) and USB are in our kext collection and were seen working on the test PC. NVMe is in the collection too.
* **Graphics**: boot text and the desktop use your PC's UEFI framebuffer, drawn in software. Accelerated graphics is in progress through the NVIDIA driver by NullMoth (RTX 20/30/40/50, separate noncommercial license).
* **Ethernet**: no driver for the Intel I217 and I219 families. No network on most real NICs.
* **Audio, Wi-Fi and Bluetooth**: no codec driver for HDA audio, and Wi-Fi and Bluetooth are not started.

For help with your own hardware, ask in `#hardware-support` on Discord.

### Will iCloud, iMessage or the App Store work?

That idea is parked. Apple services check the machine's identity, and making one up (or borrowing a real Mac's) goes against Apple's terms and can get your Apple account locked. The project won't ship fake or borrowed serial numbers.

### Can it install to my internal SSD?

There is an installer app on the stick that copies the system to an internal disk (it **erases** the disk you choose). It has only been run in QEMU so far, not on a real PC. See the [install guide](docs/install.md).

## Trust, safety and legal

### The README says it is "fully vibe coded". What does that mean?

Every line was written by an AI (Claude Code) under a human's direction. The maintainer says this up front so nobody mistakes it for audited code. It has bugs.

What keeps it honest:

* the loader's kernel patches (nearly all of them) check the bytes they expect before writing, and are skipped if they differ;
* unit tests for the file parsers, the kext collection linker and the setup tool run on any machine;
* outside reviews are welcome. Open an issue if you find something.

Read it as a research log that happens to work, not as a product.

### Is it safe to run?

* The **loader** reads its files from the USB stick and writes a short `boot.log` back to the stick (CPU, framebuffer and memory map details, no personal data). After a failed boot it also saves a `report.txt` with the kernel's log of that run.
* Once the kernel is running, **macOS has real storage drivers and can see your internal disks**, just like on a Mac. Nothing in Anathema is meant to write to them, but this is untested research code. Back up or unplug drives you can't afford to lose.
* **anathema-setup** (the Windows tool that prepares the USB stick) **erases the disk you pick**. It also lets you pick external USB SSDs and hard drives up to 256 GB, not only sticks. **Unplug every USB drive except the stick** before you start, and check the model and size on the Review screen.

### Is it legal?

Anathema contains no Apple code, firmware or images. Apple's license for macOS says it may be used on Apple-branded hardware. Anathema is research into how the platform works. What you do with it is your responsibility. This is not legal advice.

### What is the license?

MIT. Add-ons such as the NullMoth NVIDIA driver keep their own licenses. See the README's "Credits and license" section.

## Helping

### How can I help without writing code?

* **Hardware reports.** Boot the stick on your PC and share your board, CPU and GPU, a photo of the screen where it stops, and the `\anathema\report.txt` the loader leaves on the stick's EFI partition after a failed boot. See [docs/hardware.md](docs/hardware.md#reporting-your-hardware).
* **Ideas.** Add them to the [ideas repo](https://github.com/riftaway7-code/anathema-ideas). Check the index first, and if your idea is already there, add a +1 to that file instead of a new one.
* **Docs.** If something in the README or this FAQ confused you, say so. That's a bug too.

### How can I help with code?

* Read the [Where it stands section](README.md#where-it-stands) for the current problem, and pick a task from [TODO.md](TODO.md).
* Run the tests (`cargo test --workspace --exclude anathema-boot`) and add more. Parsers and the kext collection linker are good places to start.
* Open an issue before big changes, so work doesn't overlap.

### How do I follow along?

* **Watch the GitHub repo** (Watch → Custom → Releases, or All Activity if you want every commit).
* **Join the Discord** for the weekly devlog and announcements.
* The README's **Where it stands** section is the source of truth for how far it boots.
