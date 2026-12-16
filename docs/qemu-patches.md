# QEMU patches for testing

Many of the things we test in QEMU need a QEMU with extra devices or fixes: emulated network and Wi-Fi cards, the
ALC1220 codec, a laptop's ACPI devices, sleep, and fixes that macOS guests need. These changes carry QEMU's licence
(GPL-2.0-or-later), and this repository is MIT, so they are kept outside it:

- **[destinal/anthem-qemu](https://github.com/destinal/anthem-qemu/tree/anthem/v11.1.4)**, branch `anthem/v11.1.4`:
  QEMU 11.1.4 (its `v11.1.4` tag) plus one commit per device or fix. This is the canonical place for them. For plain
  patches, clone it and run `git format-patch v11.1.4..anthem/v11.1.4`.
- **[destinal/anthem, `qemu/`](https://github.com/destinal/anthem/tree/main/qemu)** documents each one: the list in
  its `README.md`, one `MODEL-*.md` per emulated device (what it models, how to start it, which Linux and Anathema
  drivers pass on it, what it does not do) and the test guests in `tests/`. Anthem's `build.sh` builds the fork at
  a pinned commit.

The first two patches, the emulated AX200 and the PCI capability order, were published in
[anathema-support](https://github.com/destinal/anathema-support) first. They are in the fork now, and that is where
they are kept.

Nothing in the loader, the kexts or the installer uses them. A stock QEMU still boots Anathema. The patches only add
what is listed there.

## Two examples

| device or fix | what it changes in QEMU | what you can test with it |
|---|---|---|
| `hw-net-intel-ax200-model` | Adds `-device iwl-ax200`, a device that looks like an Intel Wi-Fi 6 AX200 (PCI 8086:2723) to its driver, with simulated access points in front of a QEMU netdev. The AX201, AX210, 9260, Qualcomm and MediaTek cards followed in the same way. | Our Wi-Fi drivers without a real card: `tools/m27/kext/AnxWiFi80211` (the native macOS Wi-Fi interface) and `tools/m27/kext/AnathemaWiFi` (the Ethernet-style one). Firmware load, scan, open and WPA2 join, data transfer, pairwise and group rekeys. |
| `hw-pci-capabilities-ascending` | Links PCI capabilities in ascending offset order, as hardware does. Stock QEMU puts each new one at the head of the list. | Modern VirtIO devices in the guest: `virtio-blk-pci`, `virtio-net-pci`, `virtio-sound-pci` and a modern `virtio-serial-pci`. On stock QEMU, Apple's VirtIO transport never starts on them: its walk over the vendor capabilities loops between two of them forever. |

Legacy VirtIO devices (`disable-modern=on,disable-legacy=off`) work on stock QEMU and do not need the second fix.

## Use

Wi-Fi, on a stick built with `M27_NET=1 M27_WIFI=native` (or `intel`), see [WIFI.md](../tools/m27/drivers/WIFI.md):

    -netdev user,id=wan -device iwl-ax200,netdev=wan,id=wifi

| network         | security       | password   |
|-----------------|----------------|------------|
| `anathema-open` | open           |            |
| `anathema`      | WPA2-PSK, CCMP | `anathema` |

The guest needs Intel's firmware for the card. The stick build fetches it
(`tools/m27/drivers/wifi/fetch_firmware.py`).

VirtIO, for example the system disk and the network:

    -drive file=TARGET.qcow2,format=qcow2,if=none,id=target -device virtio-blk-pci,drive=target
    -netdev user,id=n0 -device virtio-net-pci,netdev=n0

The stick has to link Apple's VirtIO kexts (`com.apple.driver.AppleVirtIO`).

Each `MODEL-*.md` gives the command line for its device, and the Anthem setting where there is one (`nic=`, `wifi=`,
`laptop=on`).

## What was tested, and what was not

Each `MODEL-*.md` says what was run on its device. For the two above, with macOS 27.3 under KVM:

- Wi-Fi: both drivers attach to the emulated card and load the firmware. WPA2 join from System Settings and 50 MB
  downloads with rekeys in the middle (QEMU 11.1.3, 1 CPU).
- VirtIO: boot from `virtio-blk-pci`, network on `virtio-net-pci`, sound on `virtio-sound-pci`, adb over a modern
  `virtio-serial-pci` console (4 CPUs).

Not tested: the real cards. An emulated card is not a radio or a PHY and does not run the vendor's firmware. It
answers the way the firmware or the chip does at the host interface, so it finds driver bugs, not radio or hardware
ones.
