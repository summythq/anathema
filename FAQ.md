# Anathema FAQ

Short answers for people who just found the project. For the technical details, read the [README](README.md).

* [The basics](#the-basics)
* [Trying it](#trying-it)
* [Hardware](#hardware)
* [Trust, safety and legal](#trust-safety-and-legal)
* [Helping](#helping)

## The basics

### What is Anathema?

Anathema is a research project for x86_64 PCs. Its UEFI loader starts Apple's Intel kernel without OpenCore or Clover. The project builds a matching kext collection and userspace from macOS 27.3 (26C62).

### What boots today?

A Linux build from macOS 27 alone reached Finder, Dock and the menu bar clock in QEMU with four CPUs. The [progress table](PROGRESS.md#where-it-stands) combines several tests. Some apps still have [missing menu-bar items or other translation issues](tools/m27/aot/KNOWN-ISSUES.md).

### Why do I see two macOS 27.3 build numbers?

The system is **26C62**. The kernel and kexts come from Kernel Debug Kit **26C60**, which carries the matching kernel. The [port notes](tools/m27/r273/PORT-26C62.md) explain the comparison. Older reports mention the release candidate, 26C5056a. Keep its loader, caches and build directory separate.

### Is it running on real hardware yet?

A Ryzen 5 5500 on a BIOSTAR A520MHP reached Finder and the Dock with a locally repaired 26C5056a image on SATA and a patched USB loader. The separate B550 tests stopped earlier. The Dell OptiPlex 9020 reached a desktop and the installer agreement after password entry on an older image. The HP report covers recovery. See [tested machines](docs/hardware.md#tested-machines) before comparing results.

### What still needs testing?

The next questions are whether the current 27-only image reaches a desktop on real Intel and AMD PCs, whether the installer can complete a native install and reboot, and which devices work on each board. Seeing an app's process in a log only confirms it started. A screenshot or interaction test tells us whether its window works.

### Is this a Hackintosh?

Close, but built differently. A Hackintosh also runs Intel macOS directly on PC hardware, but it uses a community boot loader such as OpenCore. Anathema has its own loader, written for this project. It patches the kernel and fills in what a Mac's firmware would normally provide (device tree, boot arguments, small stand-ins for pieces like AMFI and the Sandbox policy).

### Where does the Intel code come from?

The 27.3 Kernel Debug Kit supplies the Intel kernel and Apple kexts. The Rosetta cryptex contains an x86_64 shared cache, and some programs still include Intel code. The build runs [m27aot](tools/m27/aot/) on selected arm64e-only programs, including `launchd`, Finder and the Dock.

### What happened to the arm64 translation idea?

The old experiment translated an arm64 **kernel** at runtime. Its crates remain in Git history. Today the kernel runs natively and the build translates **userspace** programs ahead of time. See the [boot path](ARCHITECTURE.md#boot-path).

### Will Apple Software Update work?

Keep the image pinned to 26C62. Replacing patched files or the shared cache can break the next boot. Images with [Anathema.app](docs/companion-app.md) have a separate updater for signed Anathema releases.

### Is it related to Stela?

No. Stela is a separate project. Anathema looked at it only for ideas, contains none of its code, and is not a fork.

## Trying it

### Can I try it on my PC?

Use a spare machine and disks you can erase. The [tester guide](docs/install.md) explains how to stop at a boot test. The [installer candidates](docs/install.md#experimental-installers) use different builders.

### Is there a download?

The repository contains source and build tools. The [Linux pipeline](docs/m27-linux.md) can extract the 26C62 installer and build the disk on the host. Check the [media formats](docs/install.md#building-the-stick) before writing anything.

### Can I build it on a Mac?

You can [cross-compile the UEFI loader and run host tests](README.md#build-and-test) on a Mac. Assembling a root from a running Mac requires the matching 27.3 build.

### Why did Anathema stop and say that two drives are copies?

macOS cannot tell an exact copy of its drive from the original and may change either one. Disconnect one of them. See [copied drives](docs/copied-drive.md).

## Hardware

### Which CPUs work?

The loader has Intel and AMD paths. Check the [hardware reports](docs/hardware.md) for boards, images and CPU counts. The desktop pipeline defaults to one CPU.

### Will my GPU / Wi-Fi / Ethernet / sound card work?

Check the [device notes](docs/hardware.md#devices). A desktop can use software rendering, and a driver in the source tree may be missing from your image.

### Will iCloud, iMessage or the App Store work?

Signing in is not tested yet, so don't count on it. Apple's services check which Mac they talk to, and a PC isn't one.

If you own a Mac with an Intel processor, the Anathema app can let your PC use that Mac's identity. It is off by default. Apple's terms don't allow it, and Apple can lock the account that's used with it, so never try it with your main Apple Account. Anathema doesn't make up serial numbers and doesn't come with any.

### Can it install to my internal SSD?

The experimental installer can erase an internal disk and copy the system to it. The Dell report shows the agreement sheet. It does not establish that the copy completed or that the destination booted. Read the [installer warnings](docs/install.md#the-installer-app) first.

## Trust, safety and legal

### Is it safe to run?

Use test accounts with unique, disposable passwords. Rebuild older sticks to pick up the [keyboard privacy fix](ARCHITECTURE.md#security-limitations). Signatures and sandbox rules still lack normal enforcement. Keep personal accounts, secrets and valuable data off the test system.

The kernel has storage drivers and can see internal disks. Writing USB media and installing to a target are separate destructive operations. Back up your data and disconnect drives you want to protect.

### Is it legal?

Anathema contains no Apple code, firmware or images. Apple's license for macOS says it may be used on Apple-branded hardware. Anathema is research into how the platform works. What you do with it is your responsibility. This is not legal advice.

### What is the license?

MIT. Add-ons such as the NullMoth NVIDIA driver keep their own licenses. See the README's "Credits and license" section.

## Helping

### How can I help without writing code?

* **Hardware reports.** Boot the stick on your PC and share your board, CPU and GPU, a photo of the screen where it stops, and a reviewed [boot report](docs/boot-report.md) if available. See [docs/hardware.md](docs/hardware.md#reporting-your-hardware).
* **Ideas.** Add them to the [ideas repo](https://github.com/riftaway7-code/anathema-ideas). Check the index first, and if your idea is already there, add a +1 to that file instead of a new one.
* **Docs.** If something in the README or this FAQ confused you, say so. That's a bug too.

### How can I help with code?

* Read the [Where it stands section](README.md#where-it-stands) for the current problem, and pick a task from [PROGRESS.md](PROGRESS.md).
* Run the [host tests](CONTRIBUTING.md#quick-start) and add more. Parsers and the kext collection linker are good places to start.
* Open an issue before big changes, so work doesn't overlap.

### How do I follow along?

* **Watch the GitHub repo** (Watch → Custom → Releases, or All Activity if you want every commit).
* **Join the Discord** for the weekly devlog and announcements.
* [PROGRESS.md](PROGRESS.md) tracks results and open problems.
