# Contributing to Anathema

Anathema targets macOS 27.3 on x86_64 PCs. Join the [Discord](https://discord.gg/ZSQxYC8RT7) to coordinate tests.

## Ways to help
- **Test on real hardware.** Read [docs/install.md](docs/install.md) and [docs/hardware.md](docs/hardware.md), then tell us your CPU, board, GPU and what happens. Ask for help in `#hardware-support` and file structured reports in `#hardware-reports` with a reviewed [boot report](docs/boot-report.md) when available. Photos of the boot screen are gold.
- **Pick something from [PROGRESS.md](PROGRESS.md).** Say in `dev-talk` which one you take so nobody doubles up.
- **Report bugs.** Use `bug-reports` with the exact boot text and your hardware.
- **Suggest ideas** in `ideas`.

## Working on the code
- `crates/anathema-xboot` is the UEFI loader that starts the kernel. `tools/` has the scripts that build the kext collection, the root image and the test disks (see [tools/README.md](tools/README.md)).
- Test in QEMU before requesting a hardware test. `tools/qemu/xrun_esp.sh` exercises the loader. A desktop test needs a root disk too. The shared Debian host has one QEMU slot. Check for an existing VM first and leave other contributors' runs alone.
- Record the commit, build inputs, CPU count, boot arguments, last visible milestone and what you actually tested in [PROGRESS.md](PROGRESS.md). Label results from other branches. Include a regression test or a log line with a fix.
- Use only macOS 27 inputs for new builds. See the [pipeline limitations](docs/install.md#building-the-stick) before reusing older scripts. Disclose changes to signature, entitlement, sandbox or quarantine checks in the commit and progress log.
- Keep changes small and focused, one idea per pull request.
- Commit messages: short and lowercase, for example `xboot: fix tsc ratio on zen`.
- Keep Apple binaries, keys, credentials and private paths out of commits and reports.

## Quick start

The drivers in `tools/m27/kext` are their own repository, [anathema-drivers](https://github.com/summythq/anathema-drivers), mounted as a submodule:

```sh
git clone --recurse-submodules https://github.com/summythq/anathema
# in a clone you already have:
git pull && { [ ! -d tools/m27/kext ] || [ -e tools/m27/kext/.git ] || mv tools/m27/kext ../kext-leftovers; } && git submodule update --init
```

The first time after the drivers moved, that keeps what an old checkout leaves in the folder (build output, your own
files) in `../kext-leftovers` instead of deleting it. Every worktree needs `git submodule update --init` once. To go
back to a branch from before the move: `git submodule deinit -f tools/m27/kext`, then switch.

To change a driver, commit inside `tools/m27/kext` on a branch and open the pull request in anathema-drivers. After it is merged, the new pin is committed here with `git add tools/m27/kext`.

If your branch is from before the drivers moved, `tools/release/move-branch.py` splits it for you.
The Rust toolchain is pinned in `rust-toolchain.toml`. The build tools run on Linux and macOS. Of the crates here, CI tests `anathema-bootlog` and `anathema-flash` on Windows; `anathema-media`, and everything that uses it, does not compile there. Use WSL or a Linux machine for the rest.

Run the host unit tests without Apple binaries or QEMU.
```sh
cargo test --locked -p anathema-bootlog
cargo test --locked -p anathema-translate
cargo test --locked -p anathema-update
cargo test -p anathema-media
cargo test -p anathema-kc
cargo test -p anathema-xboot
cargo test -p anathema-test
cargo test -p anathema-setup --lib --test kernel_files
cargo check -p anathema-setup --bin anathema-esp
cargo test -p anathema-flash
python3 tools/flash/auto-e2e.py target/debug/anathema-flash   # flashes a test image to a file

# m27aot has its own Cargo workspace
cargo test --manifest-path tools/m27/aot/Cargo.toml
```

Build the native UEFI loader:
```sh
rustup target add x86_64-unknown-uefi
cargo build --release -p anathema-xboot --target x86_64-unknown-uefi
```

The [architecture guide](ARCHITECTURE.md#crates) maps the crates to build stages. [CI](.github/workflows/ci.yml) also tests m27aot with `--features cranelift`. For the updater's release-script test on Windows, put Git Bash ahead of the WSL launcher on `PATH` so Bash can read Windows paths.

## Branches
Main is the trunk. Docs and PROGRESS.md can be committed straight to main.
Bigger work goes on `agent/<area>` (agents) or any descriptive branch (humans).
Merge into main after the tests pass, then delete the branch.
Agent rules are in [AGENTS.md](AGENTS.md) and the current status is in [PROGRESS.md](PROGRESS.md).

## Releases
Pushing a `v*` tag builds the loader and host tools and opens a draft GitHub release, which a person checks and publishes. Running the Release workflow by hand only builds the artifacts.

## Licensing
Anathema is open source (see LICENSE). Some pieces we build on, such as the NullMoth NVIDIA driver, have their own licenses and stay separate add-ons with credit.
