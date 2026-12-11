<p align="center">
  <img src=".github/assets/anathema-banner.png" alt="Anathema: macOS 27.3, on a PC Apple never made" width="100%">
</p>

<p align="center">
  <a href="https://github.com/summythq/anathema/stargazers"><img alt="Stars" src="https://img.shields.io/github/stars/summythq/anathema?style=for-the-badge&logo=github&labelColor=000000&color=d11a20"></a>
  <a href="https://github.com/summythq/anathema/forks"><img alt="Forks" src="https://img.shields.io/github/forks/summythq/anathema?style=for-the-badge&logo=github&labelColor=000000&color=d11a20"></a>
  <a href="https://discord.gg/ZSQxYC8RT7"><img alt="Discord" src="https://img.shields.io/badge/discord-join-d11a20?style=for-the-badge&logo=discord&logoColor=white&labelColor=000000"></a>
  <img alt="Written in Rust" src="https://img.shields.io/badge/rust-UEFI-d11a20?style=for-the-badge&logo=rust&logoColor=white&labelColor=000000">
  <img alt="macOS 27.3" src="https://img.shields.io/badge/macOS-27.3-d11a20?style=for-the-badge&logo=apple&logoColor=white&labelColor=000000">
</p>

<p align="center">
  <a href="#where-it-stands"><b>Status</b></a> ·
  <a href="#how-it-works"><b>How it works</b></a> ·
  <a href="#build-and-test"><b>Build</b></a> ·
  <a href="docs/install.md"><b>Install</b></a> ·
  <a href="docs/hardware.md"><b>Hardware</b></a> ·
  <a href="FAQ.md"><b>FAQ</b></a> ·
  <a href="PROGRESS.md"><b>Progress</b></a> ·
  <a href="CONTRIBUTING.md"><b>Contributing</b></a> ·
  <a href="https://github.com/riftaway7-code/anathema-ideas"><b>Ideas</b></a>
</p>

---

# riftaway7-code here, yes, i am still the owner and developer of Anathema, I have just moved the repository to @thecatthatflies' company and org.

Anathema boots **macOS 27** on a regular PC with **our own boot loader**. No OpenCore. It starts Apple's real Intel macOS 27 kernel from a UEFI loader, loads the kexts it needs, and brings up Apple's real userspace on top.

The native path runs Apple's Intel (x86_64) kernel and userspace directly. **It does not translate or emulate ARM at runtime.**

<p align="center">
  <img src=".github/assets/desktop-27-3.png" alt="A macOS 27.3 desktop with a Dock and a TextEdit window, running on Anathema in QEMU" width="760">
  <br>
  <sub>The macOS 27.3 desktop on Anathema (QEMU on a Debian box, 2026-12-06): Dock, wallpaper and a TextEdit window. The alert is the test disk, see below. The full menu bar has since been fixed.</sub>
</p>

> [!WARNING]
> **This is fully vibe coded.** Every line was written by an AI (Claude Code) under human direction. It has bugs, it has not been audited, and a lot of it was found by trial and error against a real macOS kernel. Read it as a research log that happens to work.

## Where it stands

Updated 2026-12-11.

macOS 27.3 reaches the full desktop in QEMU and natively on a Dell OptiPlex 9020. The kext collection now has zero Tahoe kexts, and the userspace is being recompiled from 27's own arm64 code.

The full live status table and the progress log are in [PROGRESS.md](PROGRESS.md).

> [!WARNING]
> **Anathema is still in development.** Do not expect it to work.

### The macOS 27 userspace

Apple ships no Intel build of macOS 27, so there is no ready-made x86_64 root to boot. We assemble one:

* **x86_64 code that exists.** The Rosetta cryptex on a 27.3 Mac carries an x86_64 dyld shared cache for macOS 27. It is re-signed with 4 KiB pages, since x86 kernels reject 16 KiB pages. Every other file that still carries x86_64 code is thinned out of the 27.3 install.
* **No Tahoe stand-ins.** About 1,000 of 27's programs are arm64-only. They used to be replaced by Tahoe (26.x) x86_64 builds. That is being removed: m27aot now recompiles all of them from 27's own code, and no Tahoe binary is allowed in the root.
* **A static recompiler for what is left.** Where no x86_64 build exists at all (Dock, Finder, SystemUIServer, WallpaperAgent, WindowManager), a recompiler lifts the arm64e executable to x86_64 ahead of time and links it against a small runtime. The 27.3 desktop above runs on those. Bugs in this layer are what the current work is about (struct returns through `x8`, thread-local descriptors, floating-point structs).
* **Patches for a PC.** A handful of cache and daemon patches stop things that trap on this VM: the app-sandbox, `tccd`, a few user-account updaters that wait forever on services that are not there.

Everything that rebuilds this root reads Apple's files from the Mac running it. **The repo contains no Apple software.**

## How it works

```
UEFI firmware -> anathema-xboot (loader) -> macOS 27 Intel kernel
                     |                          |
                     |  patches + stand-ins     |  our kext collection
                     v                          v
              commpage, sandbox,          storage, USB, APFS, ...
              amfi, runtime services            |
                                                v
                              Apple's launchd, dyld, WindowServer,
                              loginwindow, Dock, Finder
```

The loader gives the kernel what a Mac's firmware normally would (a fake EFI environment and kernel-collection header), applies a short list of byte patches for things the Intel kernel expects from Apple hardware (every address is specific to one kernel build, so the 27.3 move meant re-finding them), and adds small stand-ins in code space for pieces we can't run (trust cache, AMFI, sandbox). `PROGRESS.md` lists what each stand-in should become.

## Build and test

```sh
# the loader (also builds on Apple silicon Macs)
cargo build --release -p anathema-xboot --target x86_64-unknown-uefi
# result: target/x86_64-unknown-uefi/release/anathema-xboot.efi

# host unit tests
cargo test --workspace
```

The unit tests need no Apple software. A few tests that need a real KDK or the network are marked `#[ignore]`. Building the 27.3 root and stick is not a one-liner yet; see `tools/m27/r273/pipeline/`.

## Try it / help

* 🔌 Test on real hardware: see the [install guide](docs/install.md) and the [hardware list](docs/hardware.md). Ask for help in the Discord `#hardware-support` channel and file structured reports in `#hardware-reports`.
* 🛠️ Pick a task from [PROGRESS.md](PROGRESS.md) and say so in `dev-talk`.
* 📦 The repo contains no Apple software: the tools download what they need.

Issues and patches are welcome, and outside review especially. If you find a bug, an issue with the file and line and a short explanation is already a big help. For anything larger, open an issue first so work doesn't overlap. New tests are always welcome, especially for parsers and the instruction decoder.

<p align="center">
  <a href="https://discord.gg/ZSQxYC8RT7"><img alt="Join the Discord" src="https://img.shields.io/badge/join%20the%20discord-d11a20?style=for-the-badge&logo=discord&logoColor=white"></a>
</p>

---

## Legal

Anathema contains no Apple code, firmware or images. macOS is licensed by Apple for use on Apple branded hardware. This repository is research into how the platform works. What you do with it is your responsibility.

## Credits and license

MIT, see `LICENSE`. Stela is a separate project and was looked at only for ideas. Anathema is not a fork of it.

<p align="center">
  <img src=".github/assets/emblem.png" alt="" width="96">
</p>

<p align="center">
  <a href="https://star-history.com/#summythq/anathema&Date">
    <img alt="Star history" src="https://api.star-history.com/svg?repos=summythq/anathema&type=Date&theme=dark" width="600">
  </a>
</p>
