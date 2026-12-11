# Next native boot: Dell OptiPlex 9020 (2026-12-11)

This Dell is the Debian box. A native boot takes Debian down until someone power-cycles it (the TCO watchdog is
locked by the firmware). Only boot it through the coordinator, after Aiyan says yes.

## Do not boot natively yet

USB is not working in QEMU with the current collection: `qemu-xhci` ports log `createPort: failed to attach or
start port 16..20, 23` and `powerOn: deadline passed (PORTSC 0x00000000)`, and no USB keyboard or mouse use has
been verified. The Dell's keyboard and mouse are USB. Fix and verify that first.

## What this build has not proven

- The collection has zero Tahoe kexts. `AnathemaACPIPlatform` has only run on QEMU q35, never on real hardware.
- It boots with `cpus=1`.
- Verified in QEMU only: root mount and `launchd`, Ethernet (82574L: DHCP, DNS, ping, HTTPS), audio (one `afplay`,
  after a very long delay).
- Not verified anywhere on this build: login to the desktop, sleep, shutdown, USB input.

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
| xHCI | 8086:8c31 | Apple's, with the loader's port map | Blocked on the QEMU failure above |
| HD 4600 | 8086:0412 | AnathemaFB, only with `anfb=` | Never run |
| SATA (RAID mode) | 8086:2822 | AppleAHCIPort override | Worked on the Tahoe-kext build |

## Bring back

From the ESP: `anathema/report.txt`, `anathema/kernel-prev.log`, `anathema/boot.log`, `anathema/acpi/*.aml`.
Search the kernel log for `AnathemaACPI`, `AnathemaGbE:`, `AnathemaHDA:`, `AnathemaFB:`, `usb map`, `panic(`.
`AnathemaHDA:` lines give the codec ID and pin defaults.
