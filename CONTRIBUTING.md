# Contributing to Anathema

Anathema boots macOS 27 on PCs with its own loader. Come say hi in the Discord first: https://discord.gg/ZSQxYC8RT7

## Ways to help
- **Test on real hardware.** Read [docs/install.md](docs/install.md) and [docs/hardware.md](docs/hardware.md), then tell us your CPU, board, GPU and what happens. Ask for help in `#hardware-support` and file structured reports in `#hardware-reports` (attach `\anathema\report.txt` from the stick's EFI partition). Photos of the boot screen are gold.
- **Pick something from [TODO.md](TODO.md).** Say in `dev-talk` which one you take so nobody doubles up.
- **Report bugs.** Use `bug-reports` with the exact boot text and your hardware.
- **Suggest ideas** in `ideas`.

## Working on the code
- `crates/anathema-xboot` is the UEFI loader that starts the kernel. `tools/` has the scripts that build the kext collection, the root image and the test disks (see [tools/README.md](tools/README.md)).
- Test in an emulator first (QEMU). See `tools/qemu/xrun.sh` and `tools/qemu/rundisk.sh`. A boot takes several minutes in the emulator, so run several at once.
- Keep changes small and focused, one idea per pull request.
- Commit messages: short and lowercase, for example `xboot: fix tsc ratio on zen`.
- Please don't add Apple binaries or keys to the repo. The build tools fetch what they need.

## Quick start
The Rust toolchain is pinned in `rust-toolchain.toml`.

Run host unit tests (no Apple binaries or QEMU needed):
```sh
cargo test -p anathema-media
cargo test -p anathema-kc
cargo test -p anathema-xlat
cargo test -p anathema-rt --test mmu_and_memory
```

Build the native UEFI loader:
```sh
rustup target add x86_64-unknown-uefi
cargo build --release -p anathema-xboot --target x86_64-unknown-uefi
```

### Crates overview
- **Native x86_64 boot path:**
  - `anathema-xboot` — UEFI bootloader for the macOS 27 Intel kernel.
  - `anathema-kc` — Links Intel kexts from a KDK into `xkc.bin` (Rust port of `tools/kcbuild.py`).
  - `anathema-media` — Parsers and unpackers (plist, zip, IM4P/DER, LZSS, device tree, KDK).
  - `anathema-setup` — Prepares KDKs, `xkc.bin`, and the `anathema-xboot` ESP (`anathema-esp` CLI and Windows GUI).
  - `anathema-test` — Automated test, setup, QEMU boot, and report runner.
- **ARM64 translation research track (not used by the native path):**
  - `anathema-boot`, `anathema-rt`, `anathema-xlat`, `anathema-hwcheck`.

## Branches
Main is the trunk. Docs and PROGRESS.md can be committed straight to main.
Bigger work goes on `agent/<area>` (agents) or any descriptive branch (humans).
Merge into main after the tests pass, then delete the branch.
Agent rules are in [AGENTS.md](AGENTS.md) and the current status is in [PROGRESS.md](PROGRESS.md).

## Releases
Pushing a `v*` tag builds the loaders and host tools and opens a draft GitHub release, which a person checks and publishes. Running the Release workflow by hand only builds the artifacts.

## Licensing
Anathema is open source (see LICENSE). Some pieces we build on, such as the NullMoth NVIDIA driver, have their own licenses and stay separate add-ons with credit.
