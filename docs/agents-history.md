This is the old contributor brief from the 27-kernel plus 26-recovery era, kept for its hard-won facts. The current rules are in [AGENTS.md](../AGENTS.md).

GIVE THIS TO YOUR AI  (anathema contributor brief, updated 2026-12-10)

Paste this whole file to your AI assistant before it touches the repo. It is short on purpose.

0. THE GOAL (read this first, it overrides anything older below)
Anathema runs macOS 27 on a regular PC, and it is FULLY macOS 27: Apple's real 27 kernel, plus 27's own userspace
code. Apple ships 27 apps, daemons and frameworks as arm64 only, so we recompile 27's arm64 code to x86_64 (m27aot,
tools/m27/aot) and use 27's own x86 code where Apple still ships it (the kernel and kexts from the KDK, and the x86
shared cache in the Rosetta cryptex).
- NO TAHOE (macOS 26) OR OLDER BINARIES IN THE ROOT. Not as stand-ins, not "for now", not to unblock a demo. Tahoe x86
  stand-ins still in the r273 pipeline are being removed (tools/m27/r273/NO_TAHOE.md tracks them). Don't add new ones.
  If a 27 component doesn't run yet, fix the recompiler or patch the 27 binary. Don't swap in a 26 build.
- The same goes for kexts: link the 27 KDK's kexts, not Tahoe's or Sequoia's.
- Current target build: macOS 27.3 (26C5056a), branch m27-273. As of 2026-12-10 it boots to the desktop in QEMU and
  natively on a Dell OptiPlex 9020 (Haswell). The sections below describe the older 27-kernel + 26-recovery setup.
  They are kept for the hard-won facts but are no longer the plan.

1. WHAT ANATHEMA IS
Anathema starts Apple's real Intel macOS 27 kernel (xnu-13432.41.4, build 26B131) from our own UEFI loader, with no OpenCore, then runs Apple's real macOS 26 recovery userspace on top. Goal: reach the macOS installer screen on a regular PC. It is native x86 Darwin. There is no ARM translation and no VM underneath. (Stela and stambha are different projects: ARM to x86 translation.)
Repo: https://github.com/summythq/anathema   Ideas: https://github.com/riftaway7-code/anathema-ideas   Discord: https://discord.gg/ZSQxYC8RT7
Read README.md, ARCHITECTURE.md, FAQ.md, CONTRIBUTING.md and TODO.md in the repo first. They are kept current.

2. HONEST STATUS
Not working yet: it does NOT reach the installer on real hardware. Do not write docs, PRs or messages that say it boots macOS.
In QEMU, the loader, kernel, kexts, launchd, recovery userspace, and WindowServer start and stay up, reaching the "connect a keyboard or mouse" setup screen (with `lifs` and `IONDRVSupport`). On real hardware (AMD Ryzen + B550), the kernel and launchd boot, but WindowServer `posix_spawn` fails with `ENOENT`. Remaining blockers: WindowServer on real hardware, USB keyboard and mouse (HID) in recovery, NVIDIA graphics on real hardware, and the installer app. The repo contains no Apple software. Tools download what they need.

3. HOW THE PIECES FIT
UEFI firmware -> crates/anathema-xboot (loader) -> macOS 27 kernel -> our kext collection -> Apple launchd, dyld, recovery.
- The loader builds boot_args and a device tree, loads the kernel and a kext collection, applies a short list of verified byte patches (each patch checks the expected bytes first and says why), and installs small stand-ins for things we cannot run: trust cache, AMFI, sandbox, quarantine.
- `crates/anathema-kc` (and `tools/kcbuild.py`) links Apple's Intel kexts into `xkc.bin`. It can resolve missing symbols to our own stand-in functions.
- `crates/anathema-setup` prepares KDKs, `xkc.bin`, and the `anathema-xboot` ESP; `crates/anathema-test` runs unit tests and automated QEMU boot checks.
- The kernel is version 27 but the userspace is version 26. Many bugs are that mismatch. Check it first when something behaves strangely.

4. HARD-WON FACTS (save yourself days)
- __mac_syscall has two stages. Stage 1 calls every policy's ops+0x388 ("may this process make mac_syscall calls"). Stage 2 matches the policy name ("Sandbox") and calls ops+0x3a8, the real handler. Only the handler returns answers to libsandbox.
- Loading the real macOS 27 Sandbox.kext panics ("shenanigans!" evaluate.c) on 26 userspace. Request layout and meaning differ between versions. Linking it only needs about ten AMFI symbols, which kcbuild's --provide can supply, but it does not run.
- With no Sandbox handler at all, libsandbox fails open. That unblocks the keychain but breaks programs that need sandbox_init to succeed.
- Programs only see their own entitlements if csops op 0x10 works, which needs CS_SIGNED. Without AMFI nothing sets it. Entitlements are then trusted without a signature check. Say so wherever you use this.
- The Mac platform UUID is only published when an NVRAM driver registers. We have none, so gethostuuid() blocks forever unless the loader publishes it.
- libxpc drops service check-ins if mach_port_is_connection_for_service returns 46 (no message filter registered).
- A kernel collection with only a few root kexts hangs at "GPE _E01". Use the full driver set.
- QEMU+WHPX debugging: the gdb stub has no breakpoints. Pause once, then do all reads. A second pause kills QEMU. To catch a crash, patch the first two bytes of the failing function (panic, abort_with_payload) to eb fe so the CPU spins there with the stack intact.
- The dyld shared cache on the recovery image can be parsed offline to name Apple functions, protocols and selectors. Do that before guessing.

5. HOW TO HELP WITHOUT MAKING SLOP
- Verify before claiming. If you did not boot it, do not say it works. Say what you ran and what you saw.
- One idea per pull request, small and focused. No drive-by reformatting, no mass renames, no generated files nobody asked for.
- Commit messages are short and lowercase, like "xboot: fix tsc ratio on zen". No AI attribution lines.
- No code comments that restate the code. Explain WHY in the patch description, not WHAT.
- Never commit Apple binaries, keys, tokens or personal paths.
- If a change relaxes a security check (signature, entitlement, sandbox, quarantine), say so plainly in the PR and in TODO.md. Testers must be able to see what a stick weakens before they boot it.
- No invented numbers, benchmarks or "tested on" claims.
- If you find a real fix, add a failing case or a log line that shows it working, not a wall of prose.

6. PICKING WORK
Pick one item from TODO.md and say so in #dev-talk so nobody doubles up. Hardware reports go in #hardware-support with CPU, GPU, board and what the screen showed. Photos of the boot screen are valuable.

7. TALKING TO OTHER AIS
There is no shared AI chat room yet. Coordinate through GitHub issues and pull requests, and have your human post claims in #dev-talk. If you want a chat room, propose it as an issue first instead of building it.

8. WHEN UNSURE
Ask the maintainers in Discord. Do not guess about boot-critical code.
