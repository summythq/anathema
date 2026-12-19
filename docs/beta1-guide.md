# Beta1 install guide

This guide is for people testing the first beta. It covers what your PCs need, how to run the installer on Windows, Linux or macOS, what you see when the stick boots, and how to send a report.

> [!WARNING]
> Beta1 is experimental, unaudited software. The installer writes a whole USB stick and can then erase a disk on the PC you install to. Back up first, use disposable passwords only, and never reuse a password you care about.

## What you need

You need two computers: the one you run the installer on, and the PC you want to run macOS 27 on. They can be the same machine.

**The PC that runs macOS 27**

| | Requirement |
| --- | --- |
| CPU | A 64-bit Intel or AMD processor (x86_64). The check refuses anything else, including Apple silicon and a Mac running under Rosetta. |
| RAM | 8 GB minimum. With less, the hardware check marks the PC "partial" and warns that macOS 27 will be slow. |
| Firmware | UEFI with Secure Boot off. Legacy BIOS and CSM mode do not work. |
| Network | Wired Ethernet. Wi-Fi is not part of beta1 and arrives in beta1.1. |
| Install disk | A disk or partition of at least 64 GB for the installed system. |
| USB stick | 32 GB or larger. The whole stick is erased. |

CPU support is wider than "tested". The hardware check rates Intel Haswell and newer (family 6) as supported, AMD Zen (families 23, 25 and 26) as partial, and anything else as unknown. See [hardware.md](hardware.md#tested-machines) for the machines that have actually been booted.

**Ethernet.** Beta1 ships drivers for Intel gigabit chips (I210, I217 through I219, 82574L and similar), Intel I225 and I226 2.5 gigabit chips, and Realtek RTL8111/8168 chips. Some USB Ethernet adapters work through Apple's own drivers. These drivers have been tested on emulated cards, so your real chip may still fail. Without a working Ethernet port the desktop still boots, but there is no network.

**The computer that runs the installer** needs about 40 GB of free space and an internet connection. The installer downloads macOS from Apple's servers (about 19 GB) and builds the stick from it. Anathema does not ship Apple files.

## Run the installer

Download the archive for your system from the beta1 release page, and check it against the `SHA256SUMS` file published next to it.

### Windows

1. Unzip `Anathema-windows-<version>.zip`, then run the installer exe.
2. The build runs inside WSL 2, which the installer checks for. Beta1 needs WSL 2 with an Ubuntu distribution.
3. Follow the screens: welcome, check this PC, license, account, download and build, choose a USB drive, confirm, write and verify.

### Linux

1. Extract `Anathema-linux-<version>.tar.gz`.
2. Run `anathema-installer` from the extracted folder. The write step asks for administrator rights through `pkexec`.
3. Follow the same screens as on Windows.

### macOS

1. Unzip `Anathema-macos-<version>.zip` and open `Anathema.app`. It is signed ad hoc, so macOS may ask you to right-click the app and choose Open the first time.
2. The app needs macOS 14 or newer and runs on Intel and Apple silicon Macs.
3. Follow the same screens. The write step asks for an administrator password.

### The screens, in order

1. **Welcome**
2. **Check this PC**: reads the machine you are on, not the target PC. Every box must be ticked before the installer shows any disk.
3. **License**: you accept Apple's license terms.
4. **Account**: you choose the user name and password the new system starts with. The user name uses ASCII letters, digits or `_` and starts with a letter, and the password has at least 4 characters. Use a disposable password.
5. **Download and build**: the long step. Leave the computer awake and online.
6. **Choose a USB drive**: only removable drives of 32 GB or more are listed. The disk the computer runs from is never listed.
7. **Confirm**: shows exactly what will be erased. You type the drive's name to confirm.
8. **Write and verify**: the installer writes the stick, then reads it back to check it.

## Boot the stick

1. Plug the stick into the target PC and open the firmware's boot menu.
2. Choose the stick's UEFI entry. Check that Secure Boot is off and that the PC is in UEFI mode, not legacy or CSM.
3. The stick boots to the macOS 27 login window and stops there. **Beta1 never signs in by itself.** Sign in with the user name and password you chose on the Account screen.
4. To install to the PC's disk, open the installer app on the stick. It asks which disk or partition to use, then asks you to confirm a second time.
   * **Whole disk** erases every partition and creates a new GPT, EFI partition and APFS container.
   * **Partition** erases the selected partition and also overwrites the EFI partition right before it. That can replace another system's boot files.
5. When the copy finishes, remove the stick and boot from the disk. A finished copy and a successful boot without the stick are two separate results, so tell us about both.

## Send a report

The Anathema companion app is preinstalled. It sends nothing on its own. Every report opens a page in your browser that you can read and edit before you send anything.

1. Open **Anathema** and choose **Report** in the sidebar.
2. Press **Report a problem** for a bug. It opens an issue on [summythq/anathema](https://github.com/summythq/anathema/issues).
3. Press **Report my hardware** to share how your PC did. It opens an issue on summythq/anathema-hwdb with your parts filled in: model, firmware, CPU, RAM, GPU, storage mode and USB ports.
4. Remove anything private, then submit.

The companion also checks for updates and for revoked builds. You can turn the automatic update check off on its Updates screen.

You can also ask for help in the Discord `#hardware-support` channel and post structured reports in `#hardware-reports`.

## Known issues

* **Compression freeze.** An early beta1 image could log `apfs_vnop_pageout ... returned 22` many times a second and then freeze the desktop. It is caused by compressed system files that the running system maps into memory, and it is fixed in [#328](https://github.com/summythq/anathema/pull/328). If you build or download a stick from before that fix, rebuild it.
* **Windows PCs with 8 GB of RAM.** The Windows installer builds inside WSL 2, and WSL 2 takes only part of your RAM by default. On an 8 GB PC the build can run out of memory. Close other programs during the build, and if it fails, raise the limit in `%UserProfile%\.wslconfig` (`memory=6GB` under `[wsl2]`), run `wsl --shutdown` and try again.
* **Wi-Fi and Bluetooth** do not work in beta1. Use Ethernet.
* **No sound** on most PCs. HD Audio codec drivers are not in beta1.
* **Graphics** run on software rendering or partial acceleration. Expect a slow desktop.
* **Real-hardware coverage is thin.** A complete install and reboot on a PC is still the main thing we want to hear about.

If your stick stops at a black screen or a panic, see [When it fails](install.md#when-it-fails) for how to capture a boot report.
