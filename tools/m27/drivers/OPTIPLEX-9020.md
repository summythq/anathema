# Next native boot: Dell OptiPlex 9020 (2026-12-11)

This Dell is the Debian box. A native boot takes Debian down until someone power-cycles it (the TCO watchdog is
locked by the firmware). Only boot it through the coordinator, after Aiyan says yes.

## Ready for a first native test, through the coordinator

USB, the earlier blocker, works in QEMU since `bef6729` (the platform driver now keeps the power tree in step with
the device tree). Verified in QEMU on this collection:

- root mount, `launchd`, and `WindowServer` running
- USB keyboard and mouse enumerate through the loader's port map (low port numbers)
- display sleep, and wake after a keypress (one run, no control run)
- Ethernet (82574L): DHCP, DNS, TCP
- audio: a real signal reaches the codec. The first sound is slow (about 35 s, then 6 to 12 s) on the one-CPU VM,
  and it is not known whether real hardware does the same

## Known gaps

- `AppleUSBXHCI::createPort` failed for port numbers above 15 on a 30-port `qemu-xhci`. The loader now gives such ports
  a `usb-port-location`, and a stick on port 17 of a 26-port `qemu-xhci` works at SuperSpeed. Not tried on the 9020,
  whose USB 3 ports are numbered 16-21. USB 2 ports are 1-14. Plug the keyboard and mouse
  into USB 2 (black) ports. The 9020 test has no other input path if USB fails.
- `AnathemaACPIPlatform` has never run on real hardware. The collection has zero Tahoe kexts and boots with `cpus=1`.
- **`AnathemaFB` on the QEMU VGA now comes online, one run.** It used to leave the framebuffer at power state 0 (it never
  registered as a power driver), so no display appeared. Fixed: it registers in `enableController` like
  `IONDRVFramebuffer`. In QEMU the framebuffer reaches state 2, `system_profiler` lists a 1280x800 display and the screen
  shows the blue background and cursor. Not seen yet: the login window with `anfb` set, and any run on the HD 4600.
- Wi-Fi: the kext is in the collection but has never matched a device.
- Not verified: a screenshot of a drawn desktop, shutdown, system sleep.

## Build

```
WORK=<dir containing target_uuid> KDK_DIR=$HOME/aiyansclaude-work/kdk \
M27_NET=1 M27_HDA=1 M27_FB=1 M27_WIFI=1 M27_LAPTOP=1 bash tools/m27/r273/pipeline/70-stick.sh
```

`target_uuid` only changes `xargs.txt`, which is not copied below, so any valid value works.

## Install

On the stick's ESP (partition label `ANATHEMA STICK ESP`), with no VM running on an overlay of that disk (the
overlays go stale when it is written):

1. Rename the current `EFI/BOOT/BOOTX64.EFI` and `anathema/xkc.bin` to keep them as backups.
2. Copy the new `BOOTX64.EFI` and `xkc.bin` from `<WORK>/stick/` into those places.
3. Leave everything else as it is: `xargs.txt`, `xkernel`, `xcp*.bin`, `xmark.bin`, `xpatch-amd`.

Nothing needs installing on the macOS volume: every driver is inside `xkc.bin`.

First boot: no `anfb=` in `xargs.txt` (the firmware framebuffer stays in charge). Later boots, one change each:
`anfb=5`, then `anfb=1`, then `anfb=3`. A black screen means deleting `anfb=...` again.

Roll back by restoring the two backup files.

## Per device

| Device | ID | Driver | Expectation |
|---|---|---|---|
| Ethernet I217-LM | 8086:153a | AnathemaGbE | Unproven: the PCH paths (ULP, K1, PHY access) do not exist in QEMU |
| Audio, analog | 8086:8c20 | AnathemaHDA | Unproven: the Realtek codec ID and pin defaults are unknown |
| Audio, HDMI | 8086:0c0c | AnathemaHDA also matches it | No HDMI audio |
| xHCI | 8086:8c31 | Apple's, with the loader's port map | USB 2 should work; ports 16-21 doubtful |
| HD 4600 | 8086:0412 | AnathemaFB, only with `anfb=` | Never run on this GPU; loads on QEMU's VGA |
| SATA (RAID mode) | 8086:2822 | AppleAHCIPort override | Worked on the Tahoe-kext build |

## Bring back

From the ESP: `anathema/report.txt`, `anathema/kernel-prev.log`, `anathema/boot.log`, `anathema/firmware-acpi/*.aml`.
Search the kernel log for `AnathemaACPI`, `AnathemaGbE:`, `AnathemaHDA:`, `AnathemaFB:`, `usb map`, `panic(`.
`AnathemaHDA:` lines give the codec ID and pin defaults.
