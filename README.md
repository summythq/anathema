<p align="center">
  <img src=".github/assets/anathema-banner.png" alt="Anathema: macOS 27.3, on a PC Apple never made" width="100%">
</p>

<p align="center">
  <a href="https://github.com/summythq/anathema/stargazers"><img alt="Stars" src="https://img.shields.io/github/stars/summythq/anathema?style=for-the-badge&logo=github&labelColor=000000&color=d11a20"></a>
  <a href="https://github.com/summythq/anathema/forks"><img alt="Forks" src="https://img.shields.io/github/forks/summythq/anathema?style=for-the-badge&logo=github&labelColor=000000&color=d11a20"></a>
  <a href="https://github.com/summythq/anathema/releases"><img alt="Downloads" src="https://img.shields.io/github/downloads/summythq/anathema/total?style=for-the-badge&logo=github&labelColor=000000&color=d11a20"></a>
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
  <a href="docs/troubleshooting.md"><b>Troubleshooting</b></a> ·
  <a href="FAQ.md"><b>FAQ</b></a> ·
  <a href="PROGRESS.md"><b>Progress</b></a> ·
  <a href="docs/product-plan.md"><b>Roadmap</b></a> ·
  <a href="CONTRIBUTING.md"><b>Contributing</b></a> ·
  <a href="https://github.com/riftaway7-code/anathema-ideas"><b>Ideas</b></a>
</p>

---
 
# Anathema

**Website: [anathema.summyt.net](https://anathema.summyt.net)**, with the download, help and the PCs people have tried.

Anathema is a research project targeting **macOS 27.3 (26C62) on x86_64 PCs**. Its own UEFI loader starts Apple's Intel kernel directly, without OpenCore. The build tools reuse 27.3's Intel code and recompile selected arm64e programs to x86_64 ahead of time.

Project founder riftaway7-code continues to lead development under the [summythq organization](https://github.com/summythq/anathema).

<p align="center">
  <img src=".github/assets/desktop-27-3.png" alt="A macOS 27.3 desktop with a Dock and a TextEdit window, running on Anathema in QEMU" width="760">
  <br>
  <sub>QEMU desktop captured on December 6, 2026. The alert refers to the test disk.</sub>
</p>

> [!WARNING]
> **Experimental, unaudited software.** Use disposable test accounts and passwords only. Rebuild older sticks to get the [keyboard privacy fix](ARCHITECTURE.md#security-limitations). Signature, entitlement and sandbox checks remain relaxed. The installer can erase disks.

## Where it stands

As of December 23, 2026:

1. The installer is in beta. You can get the 0.1.x [releases](https://github.com/summythq/anathema/releases): a USB drive installs macOS 27.3 (26C62) on a PC, and macOS comes straight from Apple.
2. Complete installs on real PCs have worked with 0.1.0 and 0.1.1, and on a Dell XPS 8700 with a candidate of 0.1.2. The final 0.1.2 is still being tried. Other PCs stop while macOS starts, above all with newer and low-power Intel processors.
3. Graphics are not accelerated with the installer on most PCs. NVClean, for NVIDIA cards, draws the whole desktop in test starts and is not ready for everyone. It was started by m1guelkx, developed with destinal.
4. Built-in Wi-Fi, laptop keyboards and touchpads don't work yet. The new start menu, which keeps your other system starting first, has not been tried on a real PC with Windows.
5. Privacy permissions and the app sandbox don't protect you yet. Use it for testing only.

Read [before you install](docs/troubleshooting.md#stay-safe-while-you-use-this-beta), [which PCs work](docs/hardware.md), [what to do when something goes wrong](docs/troubleshooting.md) and [how the PC decides what starts](docs/start-menu.md). [PROGRESS.md](PROGRESS.md) is the engineering log, and the [release checklist](docs/release-checklist.md) says how a version goes out.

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

The loader supplies the device tree, boot arguments and kernel collection metadata. The root combines native x86_64 binaries, the Rosetta cryptex's x86_64 shared cache and programs built by [m27aot](tools/m27/aot/). The [architecture guide](ARCHITECTURE.md) maps each stage to its source.

## Build and test

From the repository root with Rust and rustup installed, build the loader and run two independent test suites.

```sh
rustup target add x86_64-unknown-uefi
cargo build --release -p anathema-xboot --target x86_64-unknown-uefi
cargo test -p anathema-xboot
cargo test --manifest-path tools/m27/aot/Cargo.toml
```

The build produces `target/x86_64-unknown-uefi/release/anathema-xboot.efi`. These steps require no Apple files. A boot test also needs the kernel, kext collection and root volume. See [Contributing](CONTRIBUTING.md#quick-start) for the other host tests.

## Try it / help

* 🔌 Test on real hardware: get the installer from the [releases](https://github.com/summythq/anathema/releases) and see the [hardware list](docs/hardware.md). Developer builds are covered by the [install guide](docs/install.md). Ask for help in the Discord `#hardware-support` channel and file structured reports in `#hardware-reports`.
* 🛠️ Pick a task from [PROGRESS.md](PROGRESS.md) and say so in `dev-talk`.
* 📦 Keep Apple software out of the repository. Build inputs depend on the pipeline you use.

Issues and patches are welcome, and outside review especially. If you find a bug, an issue with the file and line and a short explanation is already a big help. For anything larger, open an issue first so work doesn't overlap. New tests are always welcome, especially for parsers and the instruction decoder.

<p align="center">
  <a href="https://discord.gg/ZSQxYC8RT7"><img alt="Join the Discord" src="https://img.shields.io/badge/join%20the%20discord-d11a20?style=for-the-badge&logo=discord&logoColor=white"></a>
</p>

---

## Legal

Anathema contains no Apple code, firmware or images. macOS is licensed by Apple for use on Apple branded hardware. This repository is research into how the platform works. What you do with it is your responsibility.

## Credits and license

See the [MIT license](LICENSE) and [third-party notices](THIRD_PARTY.md). Stela is a separate project and was looked at only for ideas. Anathema is not a fork of it.

<p align="center">
  <img src=".github/assets/emblem.png" alt="" width="96">
</p>

<p align="center">
  <a href="https://star-history.com/#summythq/anathema&Date">
    <img alt="Star history" src="https://api.star-history.com/svg?repos=summythq/anathema&type=Date&theme=dark" width="600">
  </a>
</p>


wow you see that huge jump ^^^? thats all cuz of r/hackintosh and the videos!! thanks!!
