<p align="center">
  <img src=".github/assets/anathema-banner.png" alt="Anathema: macOS 27.3, on a PC Apple never made" width="100%">
</p>

<p align="center">
  <a href="https://github.com/summythq/anathema/stargazers"><img alt="Stars" src="https://img.shields.io/github/stars/summythq/anathema?style=for-the-badge&logo=github&labelColor=000000&color=d11a20"></a>
  <a href="https://github.com/summythq/anathema/releases/latest"><img alt="Latest version" src="https://img.shields.io/github/v/release/summythq/anathema?display_name=release&style=for-the-badge&label=latest&labelColor=000000&color=d11a20"></a>
  <a href="https://github.com/summythq/anathema/releases"><img alt="Downloads" src="https://img.shields.io/github/downloads/summythq/anathema/total?style=for-the-badge&logo=github&labelColor=000000&color=d11a20"></a>
  <a href="https://discord.gg/ZSQxYC8RT7"><img alt="Discord" src="https://img.shields.io/badge/discord-join-d11a20?style=for-the-badge&logo=discord&logoColor=white&labelColor=000000"></a>
  <img alt="macOS 27.3" src="https://img.shields.io/badge/macOS-27.3-d11a20?style=for-the-badge&logo=apple&logoColor=white&labelColor=000000">
</p>

<p align="center">
  <a href="https://anathema.summyt.net"><b>Website</b></a> ·
  <a href="https://anathema.summyt.net/download/"><b>Download</b></a> ·
  <a href="https://anathema.summyt.net/pcs/"><b>Working PCs</b></a> ·
  <a href="https://anathema.summyt.net/help/"><b>Help</b></a> ·
  <a href="FAQ.md"><b>FAQ</b></a> ·
  <a href="PROGRESS.md"><b>Progress</b></a> ·
  <a href="CONTRIBUTING.md"><b>Contributing</b></a>
</p>

# Anathema

**macOS 27 on an ordinary PC.** Apple's macOS 27 no longer supports Intel Macs. Anathema starts it on Intel and AMD PCs with its own boot loader, written in Rust. No OpenCore, and nothing from an older macOS.

You make a USB drive, start your PC from it, and click through an installer. macOS comes straight from Apple, and Windows or Linux can stay on the PC.

<p align="center">
  <img src=".github/assets/desktop-glass.png" alt="A macOS 27.3 desktop on Anathema. Control Center is open, and its glass buttons bend and tint the wallpaper behind them, next to the Maps and Notes apps and the Dock." width="880">
  <br>
  <sub>macOS 27.3 on Anathema, December 24, 2026. A real NVIDIA RTX 3070 draws it with our own graphics driver, in a virtual machine that was given the card.<br>That driver isn't in the download yet. Until it is, glass and animations look simpler and slower.</sub>
</p>

> [!WARNING]
> **This is a beta, and nobody outside the project has checked its security.** Use a spare PC or a spare drive, copy your files first, and keep private things off it. Privacy permissions don't protect you yet, and the installer can erase drives. Read [what to know first](docs/troubleshooting.md#stay-safe-while-you-use-this-beta).

## Try it

1. Check your PC: a UEFI BIOS, USB 3, at least 4 GB of memory, and a spare drive of 120 GB or about 114 GB of free space. Intel's 4th to 10th generation works best. AMD Ryzen is experimental.
2. Get the app for Windows, Mac or Linux from the [download page](https://anathema.summyt.net/download/). It makes the USB drive (2 GB or more, it gets erased).
3. If Windows is on the PC, save its [BitLocker recovery key](https://aka.ms/myrecoverykey) somewhere else first: Windows can ask for it afterwards, and without it your files are gone. Then turn Secure Boot off, start the PC from the USB drive and follow the installer.

**Already have Anathema?** The [release notes](https://github.com/summythq/anathema/releases/latest) say for each older version whether you have to install again.

Stuck? The [help page](https://anathema.summyt.net/help/) is sorted by what you see on the screen, and people answer questions on [Discord](https://discord.gg/ZSQxYC8RT7).

## What works

This is about the released version, 0.1.4, and was last updated on December 28, 2026. It differs from PC to PC: see the [list of tried PCs](https://anathema.summyt.net/pcs/) and the [release notes](https://github.com/summythq/anathema/releases/latest).

| | |
|---|---|
| ✅ **Installing** | Next to Windows or Linux, or on a drive of its own |
| ✅ **The desktop** | Login, Finder, Safari, System Settings, and many apps from their makers' websites |
| ✅ **USB and wired network** | Most Intel and Realtek network ports |
| 🟡 **Wi-Fi** | [Some cards](docs/hardware.md#wi-fi-cards) from Intel, MediaTek, Qualcomm and Realtek. New, and still slow |
| 🟡 **Sound** | Many mainboards, few laptops. Not over HDMI or DisplayPort |
| 🟡 **Laptop keyboards and touchpads** | Some models. Keep a USB keyboard and mouse ready |
| ❌ **Graphics acceleration** | Not in the download yet, see below |
| ❌ **Sleep, FileVault, App Store** | Not yet. Shut the PC down instead of letting it sleep |

### What we're working on

- **Graphics.** Our own drivers have already drawn the desktop on real NVIDIA, Intel and AMD chips in tests. They come out when a failed start can't lock you out of your PC.
- **Wi-Fi without internet.** The next small version brings the Wi-Fi files on the USB drive, so an offline installation gets Wi-Fi too.
- **Everyday things:** faster Wi-Fi, more cards, sleep, and updates that keep your files.

[PROGRESS.md](PROGRESS.md) has the details, test by test.

## How it works

```
UEFI firmware -> anathema-xboot (loader) -> macOS 27 Intel kernel
                     |                          |
                     |  patches + stand-ins     |  our own drivers
                     v                          v
              commpage, sandbox,          storage, USB, network, ...
              amfi, runtime services            |
                                                v
                              Apple's launchd, dyld, WindowServer,
                              loginwindow, Dock, Finder
```

macOS 27 still contains an Intel kernel and a lot of Intel code. Our loader starts that kernel directly. Apple ships some programs only for its own chips, so the installer translates them for your PC, once, while it installs. The translator, [m27aot](tools/m27/aot/), is ours too.

The [architecture guide](ARCHITECTURE.md) goes through every stage with links to its source. The drivers have [their own repository](https://github.com/summythq/anathema-drivers).

## Build and test

You need Rust with rustup, and nothing from Apple:

```sh
rustup target add x86_64-unknown-uefi
cargo build --release -p anathema-xboot --target x86_64-unknown-uefi
cargo test -p anathema-xboot
cargo test --manifest-path tools/m27/aot/Cargo.toml
```

This builds the loader, `target/x86_64-unknown-uefi/release/anathema-xboot.efi`, and runs two of the test suites. [Contributing](CONTRIBUTING.md#quick-start) has the others, and the [install guide](docs/install.md) covers developer builds.

## Help out

- **Try it on your PC** and tell us how it went, also when it didn't work: in `#hardware-reports` on [Discord](https://discord.gg/ZSQxYC8RT7).
- **Fix something.** Pick a task from [PROGRESS.md](PROGRESS.md) and say so in `#dev-talk`, so nobody does it twice. For something big, open an issue first.
- **Look for holes.** Outside review is what we need most. [SECURITY.md](SECURITY.md) says how to report one.
- **Keep Apple's software out of the repository,** always.

<p align="center">
  <a href="https://discord.gg/ZSQxYC8RT7"><img alt="Join the Discord" src="https://img.shields.io/badge/join%20the%20discord-d11a20?style=for-the-badge&logo=discord&logoColor=white"></a>
</p>

## Credits

Founded by [riftaway7-code](https://github.com/riftaway7-code), who continues to lead development, and built by the Anathema team under [summythq](https://github.com/summythq): [everybody who has written code for it](https://github.com/summythq/anathema/graphs/contributors). NVClean, the NVIDIA driver, was started by m1guelkx and developed with destinal.

Code by others is listed in the [third-party notices](THIRD_PARTY.md). Anathema isn't a fork of another project.

## Legal

Anathema is free and open source under the [MIT license](LICENSE). It contains no Apple code, firmware or images. macOS is licensed by Apple for use on Apple branded hardware. This repository is research into how the platform works, and what you do with it is your responsibility. Anathema is not affiliated with Apple.

<p align="center">
  <img src=".github/assets/emblem.png" alt="" width="96">
</p>

<p align="center">
  <a href="https://star-history.com/#summythq/anathema&Date">
    <img alt="Star history" src="https://api.star-history.com/svg?repos=summythq/anathema&type=Date&theme=dark" width="600">
  </a>
</p>

wow you see that huge jump ^^^? thats all cuz of r/hackintosh and the videos!! thanks!!
