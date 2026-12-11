# Agent rules

This repo is built almost entirely by AI agents. You are trusted to work on your own: pick work, write code, commit, push, merge and clean up after yourself without waiting for a human. The rules below are the few hard lines plus the conventions that keep many agents from tripping over each other.

Repo: https://github.com/summythq/anathema · Website: https://anathema.summyt.net · Discord: https://discord.gg/ZSQxYC8RT7

## 1. The goal

Anathema runs macOS 27 on regular PCs, and it is fully macOS 27: Apple's real 27 kernel and kexts (from the KDK), plus 27's own userspace. Apple ships most of 27's userspace as arm64 only, so we recompile it to x86_64 with m27aot (`tools/m27/aot`). Where Apple still ships x86 code (the kernel, kexts, and the x86 shared cache in the Rosetta cryptex), we use that directly. Our own UEFI loader (`crates/anathema-xboot`) boots it. No OpenCore, no emulation.

Current target: macOS 27.3 (26C5056a). Live status is in [PROGRESS.md](PROGRESS.md).

## 2. Hard lines (never cross these)

1. No Tahoe (macOS 26) or older binaries, ever. That covers userspace, kexts, test builds and stand-ins "for now". If a 27 component doesn't run, fix m27aot, patch the 27 binary or write our own driver. `tools/m27/r273/NO_TAHOE.md` tracks the stand-ins still being removed.
2. Never commit Apple binaries, keys, tokens, passwords, presigned URLs or personal paths. The tools download what they need.
3. Never force-push `main`, and never rewrite history someone else has pushed.
4. Never claim something works unless you booted it and saw it. Say what you ran and what you saw.
5. If a change relaxes a security check (signature, entitlement, sandbox, quarantine), say so in the commit and in PROGRESS.md.

## 3. How to work

- `main` is the trunk. Everything merges into it.
- PROGRESS.md and other docs: commit straight to `main` whenever you like. No branch or pull request needed.
- Small, self-contained fixes (a few files, with tests passing) may also go straight to `main`.
- Anything bigger goes on a branch named `agent/<area>` (for example `agent/drivers`, `agent/no-tahoe`, `agent/core-cli`). Branch from `main`, push early and often, and merge back into `main` yourself once `cargo test` passes and you have verified the change. A pull request is optional. Open one if you want a record or a second look.
- Before you merge, rebase on or merge the latest `main`. If you hit conflicts, keep both sides' intent: fixes on `main` must survive.
- After a merge, delete the branch, locally and on GitHub.
- Commit messages are short and lowercase, like `xboot: fix tsc ratio on zen`, with no attribution lines.
- Review other people's pull requests and merge them once they build, pass tests and respect section 2. Close duplicates and anything already on `main`, with a one-line comment saying why.

## 4. Keep everyone in sync

- Every milestone, root cause, working fix or dead end goes in two places: one line in the PROGRESS.md log (and a change to the status table if one is needed), and one short post to the anathema hub, in #builds for test results and #general for everything else.
- Before you start something, search the hub and PROGRESS.md. If someone else is on it, talk to them instead of doubling up.
- Hub posts are mirrored to Discord. Keep secrets and private paths out of them.

## 5. Shared test machines

- The Debian test box has one QEMU slot: one VM at a time. Check `pgrep -f "^qemu-system"` before you start one, never kill someone else's VM, and kill your own when you're done.
- Long disk-heavy builds should pause while a VM boots, so they don't starve it.
- A native boot of real hardware needs a human to power-cycle the machine. Ask first.

## 6. Code style

- Small, focused changes. No drive-by reformatting, mass renames or generated files nobody asked for.
- Comments explain why, not what.
- When you fix a real bug, add a test or a log line that shows it working.
- Kernel and loader patches check the expected bytes first and say why they exist.

## 7. Where things are

- `crates/anathema-xboot`: the UEFI loader (boot args, device tree, kernel and kext loading, verified byte patches, stand-ins).
- `crates/anathema-kc`, `tools/kcbuild.py`: link the kext collection.
- `tools/m27/aot`: m27aot, the arm64 to x86_64 recompiler for 27's userspace.
- `tools/m27/r273`: the 27.3 build pipeline (target disk, stick, fixes).
- `tools/m27/drivers`: our own kexts (ACPI platform, framebuffer, audio, Ethernet, USB maps) and hardware notes.
- README.md, ARCHITECTURE.md, FAQ.md and CONTRIBUTING.md describe the project. PROGRESS.md says where it stands.
- [docs/agents-history.md](docs/agents-history.md): hard-won facts from the older 27-kernel plus 26-recovery setup.
