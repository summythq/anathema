# Anathema beta 1: tester guide

Anathema runs macOS 27 on an ordinary Intel PC. This is an early beta. It works on some machines and not on others, and your report is how we find out which.

You build your own stick. The download has no Apple code in it. The tool fetches Apple's macOS 27.3 installer from Apple, after you accept Apple's license, and builds the system from that on your machine.

## What you need

- A PC with an Intel CPU from Haswell (4th generation Core, 2013) or newer. AMD is not part of this beta.
- UEFI boot with Secure Boot off.
- 8 GB of RAM or more.
- A USB stick of 64 GB or more. The build erases it.
- A Linux computer to build on (this can be the same PC, or a live USB with a Linux desktop). It needs about 90 GB of free disk space, `clang` 17 or newer, and a working internet connection for the first step.
- Time. The build recompiles about a thousand Apple programs for your CPU and has not been timed on a typical machine yet. Plan for several hours.

## Fetch, build, write

Download `anathema-beta1-linux-x86_64.tar.gz` and its `SHA256SUMS` from `<RELEASE URL>`, then:

```bash
sha256sum -c SHA256SUMS
tar -xzf anathema-beta1-linux-x86_64.tar.gz
cd anathema-beta1
```

Check that your PC is in range. Anything marked `unsupported` will not work yet:

```bash
./anathema-core check
```

Read Apple's license, then accept it and download the installer (about 19 GB):

```bash
./anathema-core fetch --cache ~/anathema-cache
./anathema-core fetch --cache ~/anathema-cache --accept-license
```

Build the system. Choose the account name and password you will use at the login window. The password is read from the terminal and never shown or stored in your shell history:

```bash
read -rs PW
printf '%s\n' "$PW" | ./anathema-core build --cache ~/anathema-cache --out ~/anathema-out --user yourname --password-stdin
```

Find your stick, then write it. Use the disk id that `disks` shows for the stick, not for your system disk. The tool refuses the system disk and asks you to repeat the id:

```bash
./anathema-core disks
sudo ./anathema-core write-stick --out ~/anathema-out --disk sdX --confirm sdX
```

Boot the target PC from the stick (the UEFI boot menu, usually F12 or F10). The first boot is slow.

## Known limits

- One CPU core. Everything runs on a single core, so it is slow.
- No ethernet and no Wi-Fi. There is no network driver yet.
- No GPU acceleration. The desktop is drawn in software on the framebuffer.
- Spotlight is off.
- Sound is untested.
- Intel only. AMD CPUs are not supported in this beta.
- After you type your password at the login window, expect a spinner for about 2 minutes before the desktop. That's normal, don't power off.

## Report back

Join the Anathema Discord (`<INVITE LINK>`) and post in `#hardware-reports`, whether it worked or not. Include:

- Your PC model and CPU (`anathema-core check` prints most of it).
- How far it got: stick not detected, black screen, Apple logo, desktop, login.
- A photo of the screen if it stopped.
- The report file from this command, which holds the build log and the hardware check:

```bash
./anathema-core report --out ~/anathema-out --zip ~/anathema-report.zip
```

Look through the zip before you attach it. It should hold logs only, never your password.

---

# Release notes draft: Anathema beta 1

Anathema beta 1 is the first public build. It boots macOS 27.3 on Intel PCs without a Mac or OpenCore, from a UEFI loader we wrote.

**Works:** [CONFIRM: boots to login on a Dell OptiPlex 9020.] The rest of the tested list goes here once each machine is confirmed.

**Does not work yet:** more than one CPU core, ethernet, Wi-Fi, GPU acceleration, Spotlight, AMD CPUs.

**What is in the download:** the `anathema-core` build tool for Linux x86_64, the boot loader, our drivers and the runtime for the recompiled programs. There is no Apple code in it. `anathema-core fetch` downloads Apple's installer from Apple after you accept their license.

**Checksum:** the SHA-256 of `anathema-beta1-linux-x86_64.tar.gz` is in `SHA256SUMS`.

**Report:** `#hardware-reports` on the Anathema Discord. Hardware that works and hardware that does not are both useful.
