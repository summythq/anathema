# Anathema FAQ

Short answers for people who just found the project. The website has the same questions, the download and help for common problems: [anathema.summyt.net](https://anathema.summyt.net).

These answers were checked on December 26, 2026 and apply to installer 0.1.2.

* [The basics](#the-basics)
* [Trying it](#trying-it)
* [Trust, safety and legal](#trust-safety-and-legal)
* [Under the hood](#under-the-hood)
* [Helping](#helping)

## The basics

### What is Anathema?

Anathema is a free, open source project that puts macOS 27 on an ordinary PC with an Intel or AMD processor. You make a USB stick, start your PC from it, and it installs macOS from Apple. It is still a beta: it works on some PCs, not on all, and much is still missing.

### Is this a Hackintosh?

It is close, but built differently. A Hackintosh usually runs macOS on a PC with a community boot loader such as OpenCore. Anathema has its own boot loader, written for this project, and uses neither OpenCore nor Clover. It patches Apple's kernel and fills in what a Mac's firmware would normally provide.

### Which macOS do I get, and does it update?

You get macOS 27.3 (26C62), straight from Apple. Apple's update check is switched off, and a newer Anathema installer does not change a system you already installed. Keep the system on 26C62: replacing patched files can stop it from starting.

### Is it free, and who makes it?

Yes, it is free. Anathema is a Summyt project, made in the open on GitHub with contributors. The code is under the [MIT license](LICENSE), and add-ons such as the NullMoth NVIDIA driver keep their own licenses. It is not affiliated with Apple.

## Trying it

### Will it work on my PC?

Maybe. It works best with Intel Core processors from the 4th to the 10th generation, AMD Ryzen is experimental, and newer or low-power Intel chips most likely don't work yet. You need a spare drive of 120 GB or more (or 114 GB of empty space), a USB stick and an internet connection. See [which PCs work](docs/hardware.md).

### What works, and what doesn't yet?

macOS installs and reaches the desktop on real Intel and AMD PCs. Graphics are not sped up on most PCs, so animations are slow and games don't run well. Some apps don't open yet, and screenshots don't work. [Troubleshooting](docs/troubleshooting.md) covers the problems we know about.

### Do Wi-Fi, sound and sleep work?

Built-in Wi-Fi doesn't work in macOS yet, so use a network cable. Sound has been confirmed on two PCs so far, and sleep has not been confirmed on a real PC. Laptop keyboards and touchpads don't work yet, so plug in USB ones.

### Will iCloud, iMessage or the App Store work?

The App Store doesn't install apps. Apple services check the machine's identity, and making one up (or borrowing a real Mac's) goes against Apple's terms and can get your Apple account locked. The project won't ship fake or borrowed serial numbers.

### How do I install it?

Get the app from the [download page](https://anathema.summyt.net/download/) and let it make a USB stick. If the PC has Windows, save its BitLocker recovery key first. Then turn off Secure Boot and Resize BAR in your PC's settings screen (often called BIOS). Then start the PC from the stick and follow along, which takes one to three hours.

### Will it delete my files, and can I keep Windows?

The installer erases only what you choose and tells you first, and Windows can stay, though we haven't tried this on a real PC with Windows yet. Making the USB stick erases the stick. Back up your files, and save your Windows BitLocker recovery key before you start. Don't use a PC with [drives joined by Intel RAID](https://anathema.summyt.net/help/#raid).

### Why did Anathema stop and say that two drives are copies?

macOS cannot tell an exact copy of its drive from the original and may change either one. Disconnect one of them. See [copied drives](docs/copied-drive.md).

### Where do I get help?

The [help page](https://anathema.summyt.net/help/) is sorted by what you see on the screen. After that, ask on [Discord](https://discord.gg/ZSQxYC8RT7), in `#hardware-support`. [Drivers](https://anathema.summyt.net/drivers/) lists extra drivers people made for other hardware.

## Trust, safety and legal

### Is it safe?

Not for anything private or important. In this beta a program can use your camera, microphone, screen and files without macOS asking you, so only run software you trust, and use passwords you can afford to lose. Found a security problem? [Tell us privately](SECURITY.md).

### Is it legal, and does it contain Apple's software?

Anathema contains no Apple code, firmware or images. Apple's license for macOS says it may be used on Apple-branded hardware. Anathema is research into how the platform works, and what you do with it is your responsibility. This is not legal advice.

## Under the hood

### Where does the Intel code come from?

The 27.3 Kernel Debug Kit supplies the Intel kernel and Apple's kernel extensions. The Rosetta cryptex contains an x86_64 shared cache, and some programs still include Intel code. The build runs [m27aot](tools/m27/aot/) on selected arm64e-only programs, including `launchd`, Finder and the Dock, to recompile them for x86_64.

### Why are there two macOS 27.3 build numbers?

The system is **26C62**. The kernel and kernel extensions come from Kernel Debug Kit **26C60**, which carries the matching kernel. The [port notes](tools/m27/r273/PORT-26C62.md) explain the comparison.

### What happened to the arm64 translation idea?

The old experiment translated an arm64 **kernel** while it ran. Its crates remain in Git history. Today the kernel runs natively and the build translates **userspace** programs ahead of time. See the [boot path](ARCHITECTURE.md#boot-path).

### Can I build it on a Mac?

You can [cross-compile the UEFI loader and run host tests](README.md#build-and-test) on a Mac. Assembling a system from a running Mac requires the matching 27.3 build.

### Is it related to Stela?

No. Stela is a separate project. Anathema looked at it only for ideas, contains none of its code, and is not a fork.

## Helping

### How can I help without writing code?

* **Hardware reports.** Try it on your PC and share your board, processor and graphics card, how far it got and a photo of the screen if it stops. See [reporting your hardware](docs/hardware.md#reporting-your-hardware).
* **Ideas.** Add them to the [ideas repo](https://github.com/riftaway7-code/anathema-ideas). Check the index first, and if your idea is already there, add a +1 to that file instead of a new one.
* **Docs.** If something here or in the README confused you, say so. That's a bug too.

### How can I help with code?

* Pick a task from [PROGRESS.md](PROGRESS.md) and say so in `#dev-talk`.
* Run the [host tests](CONTRIBUTING.md#quick-start) and add more. Parsers and the kext collection linker are good places to start.
* Open an issue before big changes, so work doesn't overlap.

### How do I follow along?

Watch the GitHub repo, or join the [Discord](https://discord.gg/ZSQxYC8RT7). [PROGRESS.md](PROGRESS.md) tracks results and open problems.
