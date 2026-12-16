# Driver coverage: Dell XPS 8900 (guessed inventory)

**This inventory is a guess.** It was put together from public information about the Dell XPS 8900 (Intel H170,
Sunrise Point-H PCH, Skylake i7-6700, DSDT OEM table id `CBX3`), not read from the owner's PC. The least certain parts
are listed at the top of the report. Replace it with the output of `tools/hwprobe/hwprobe.sh` or the loader's
`\anathema\hwdump.txt` ([how](../driver-coverage.md#getting-an-inventory)) as soon as there is one.

Boot image: the 26C62 `xkc.bin` of a recent test stick (84 kexts; ours: AnathemaAccel, AnathemaACPIPlatform,
AnathemaAMFI, AnathemaUSBMap, AnathemaEM, AnathemaHDA, AnathemaFB). Missing devices were also looked up in the
26C60 KDK's Extensions folder and in `tools/m27/kext`.

```sh
anathema-drvcov tools/hwprobe/fixtures/dell-xps8900-guess.txt --kc xkc.bin \
    --also KDK-26C60/Extensions --also tools/m27/kext
```

What it says, in short:

- Graphics (HD 530): AnathemaFB's personality matches (its `probe()` knows Gen9). No accelerator: software rendering.
- SATA (`8086:a102`, AHCI mode): Apple's `AppleIntelPchSeriesAHCI`. In RAID mode (`8086:2822`) the stick's
  `AppleAHCI` override matches instead (checked separately with `lspci -nn` input, below).
- USB 3.0 xHCI (`8086:a12f`): `AppleUSBXHCIPCI`; the controller has 26 root ports, so the loader's USB map has to pick 15.
- HD Audio (`8086:a170`): AnathemaHDA. The codec (guessed as Realtek ALC891 / Dell ALC3861) is driven by AnathemaHDA's
  azalia code; the real codec id will come from the Linux probe.
- Ethernet, Killer E2400 (`1969:e0a1`): **missing** from this image. `AnathemaALC` (tools/m27/kext) matches it and only
  needs to be built into the stick.
- Wi-Fi (QCA6174, if fitted) and its Bluetooth: no driver anywhere.
- Keyboard, mouse, USB stick: Apple's HID and mass storage drivers. The USB card reader (vendor-specific class): none.

## Report


> GUESS: made from public data about the Dell XPS 8900 (H170 / Sunrise Point-H, DSDT table id CBX3), not read from the owner's PC. Replace it with the real hwprobe.sh or hwdump.txt output.

> guess: least certain are the subsystem ids (1028:06b9), board name, BIOS version, audio codec, Wi-Fi card (Killer 1535 = QCA6174), USB card reader and peripherals, SATA mode (AHCI here; Dell often ships RAID On, 8086:2822) and whether a discrete GPU is fitted (none here)

- Machine: Dell Inc. XPS 8900 (board Dell Inc. 0XJ8C4 A00), BIOS Dell Inc. 2.x (guess)
- CPU: Intel(R) Core(TM) i7-6700 CPU @ 3.40GHz
- DSDT: OEM `DELL`, table id `CBX3`, revision 01072009
- Inventory from: fixture
- Boot image: xkc.bin (84 kexts, 7 of them ours, 256 personalities)
- Also searched for missing devices: KDK-26C60/Extensions + tools/m27/kext (895 kexts)
- PCI: 14 functions: 6 with a driver, 0 maybe, 2 missing, 6 need none
- USB: 5 devices: 3 with a driver, 0 maybe, 2 missing

Matching is passive: the personality's matching keys only. A driver's probe() can still turn the device down.

### Notable devices

- GPU: 00:02.0 8086:1912 (1028:06b9) (Intel Skylake-S GT2 [HD Graphics 530]): framebuffer: `AnathemaFB` [ours]; accelerator: none (software rendering)
- storage: 00:17.0 8086:a102 (1028:06b9) (Intel Q170/Q150/B150/H170/H110/Z170/CM236 Chipset SATA Controller [AHCI Mode]): `AppleIntelPchSeriesAHCI` (AppleAHCIPort, score 2000)
- audio: 00:1f.3 8086:a170 (1028:06b9) (Intel 100/C230 Series Chipset Family HD Audio): `AnathemaHDADevice` (hda, score 1000) [ours]
- network: 02:00.0 168c:003e (1a56:1535) (Qualcomm Atheros QCA6174 802.11ac Wireless Network Adapter): no driver
- network: 03:00.0 1969:e0a1 (1028:06b9) (Qualcomm Atheros Killer E2400 Gigabit Ethernet Controller): no driver

### PCI

| BDF | IDs | Class | Name | Driver | Ours | Status |
|---|---|---|---|---|---|---|
| 00:00.0 | 8086:191f (1028:06b9) | 060000 host bridge | Intel Xeon E3-1200 v5/E3-1500 v5/6th Gen Core Processor Host Bridge/DRAM Registers | — |  | none (not needed) |
| 00:02.0 | 8086:1912 (1028:06b9) | 030000 VGA | Intel Skylake-S GT2 [HD Graphics 530] | `AnathemaFB` (fb, IOFramebuffer, score 60000) [ours] | yes | ok |
| 00:14.0 | 8086:a12f (1028:06b9) | 0c0330 USB xHCI | Intel 100/C230 Series Chipset Family USB 3.0 xHCI Controller | `AppleUSBXHCIPCI` (AppleUSBXHCIPCI, score 0) |  | ok |
| 00:14.2 | 8086:a131 (1028:06b9) | 118000 signal processing | Intel 100/C230 Series Chipset Family Thermal Subsystem | — |  | none (not needed) |
| 00:16.0 | 8086:a13a (1028:06b9) | 078000 communication | Intel 100/C230 Series Chipset Family MEI #1 | — |  | none (not needed) |
| 00:17.0 | 8086:a102 (1028:06b9) | 010601 SATA | Intel Q170/Q150/B150/H170/H110/Z170/CM236 Chipset SATA Controller [AHCI Mode] | `AppleIntelPchSeriesAHCI` (AppleAHCIPort, score 2000) |  | ok |
| 00:1c.0 | 8086:a110 (1028:06b9) | 060400 PCI bridge | Intel 100/C230 Series Chipset Family PCIe Root Port #1 | `IOPCI2PCIBridge` (IOPCIFamily, score 0) |  | ok |
| 00:1c.3 | 8086:a113 (1028:06b9) | 060400 PCI bridge | Intel 100/C230 Series Chipset Family PCIe Root Port #4 | `IOPCI2PCIBridge` (IOPCIFamily, score 0) |  | ok |
| 00:1f.0 | 8086:a144 (1028:06b9) | 060100 ISA bridge | Intel H170 Chipset LPC/eSPI Controller | — |  | none (not needed) |
| 00:1f.2 | 8086:a121 (1028:06b9) | 058000 memory | Intel 100/C230 Series Chipset Family PMC | — |  | none (not needed) |
| 00:1f.3 | 8086:a170 (1028:06b9) | 040300 HD Audio | Intel 100/C230 Series Chipset Family HD Audio | `AnathemaHDADevice` (hda, score 1000) [ours] | yes | ok |
| 00:1f.4 | 8086:a123 (1028:06b9) | 0c0500 SMBus | Intel 100/C230 Series Chipset Family SMBus | — |  | none (not needed) |
| 02:00.0 | 168c:003e (1a56:1535) | 028000 network | Qualcomm Atheros QCA6174 802.11ac Wireless Network Adapter | — |  | **MISSING** |
| 03:00.0 | 1969:e0a1 (1028:06b9) | 020000 Ethernet | Qualcomm Atheros Killer E2400 Gigabit Ethernet Controller | — |  | **MISSING** |

- 00:02.0 8086:1912 (1028:06b9): AnathemaFB matched by IOPCIClassMatch; lower in line: IONDRVFramebuffer (score 0)
- 00:14.0 8086:a12f (1028:06b9): AppleUSBXHCIPCI matched by IOPCIClassMatch; also: AnathemaUSBMap (usbmap, sets the port map in probe(), never attaches); 26 root ports (usb1:usb2:16 usb2:usb3:10); over 15 ports: AppleUSBXHCI keeps 15, the loader's USB map (AnathemaUSBMap) picks which
- 00:17.0 8086:a102 (1028:06b9): AppleIntelPchSeriesAHCI matched by IONameMatch pci8086,a102 (compatible); lower in line: AppleAHCI (score 800)
- 00:1c.0 8086:a110 (1028:06b9): IOPCI2PCIBridge matched by IOPCIClassMatch
- 00:1c.3 8086:a113 (1028:06b9): IOPCI2PCIBridge matched by IOPCIClassMatch
- 00:1f.3 8086:a170 (1028:06b9): AnathemaHDADevice matched by IOPCIClassMatch; codec 10ec:0867 ALC891 (Dell: ALC3861, guess), subsystem 1028:06b9; codec 8086:2809 Skylake HDMI, subsystem 8086:0101; AnathemaHDA drives the codec itself (OpenBSD azalia code, no per-codec matching); 27 has no AppleHDA
- 03:00.0 1969:e0a1 (1028:06b9): not in this boot image, but would match: `AnathemaALC` (alc, score 1000) [ours]; `AppleUIOPCI` (AppleUIO, score 5000)

### USB

| Port | IDs | Class | Name | Driver | Ours | Status |
|---|---|---|---|---|---|---|
| 1-3 | 413c:2113 | 00/00/00 | Dell KB216 Wired Keyboard | device: `AppleUSBHostCompositeDevice` (AppleUSBHostCompositeDevice, score 0)<br>if0 03/01/01: `IOUSBHostHIDDevice` (IOUSBHostHIDDevice, score 0)<br>if1 03/00/00: `IOUSBHostHIDDevice` (IOUSBHostHIDDeviceSafeBoot, score 0) |  | ok |
| 1-4 | 413c:301a | 00/00/00 | PixArt Dell MS116 USB Optical Mouse | device: `AppleUSBHostCompositeDevice` (AppleUSBHostCompositeDevice, score 0)<br>if0 03/01/02: `IOUSBHostHIDDevice` (IOUSBHostHIDDeviceSafeBoot, score 0) |  | ok |
| 1-7 | 0cf3:e300 | e0/01/01 | QCA61x4 Bluetooth 4.0 | if0 e0/01/01: —<br>if1 e0/01/01: — |  | **MISSING** |
| 1-9 | 0bda:0129 | ff/ff/ff | Generic USB2.0-CRW | if0 ff/06/50: — |  | **MISSING** |
| 2-2 | 0781:5583 | 00/00/00 | SanDisk Ultra Fit | device: `AppleUSBHostCompositeDevice` (AppleUSBHostCompositeDevice, score 0)<br>if0 08/06/50: `IOUSBMassStorageInterfaceNub` (IOUSBMassStorageDriver, score 0) |  | ok |

- 1-3 413c:2113: AppleUSBHostCompositeDevice matched by bDeviceClass=0x0, bDeviceSubClass=0x0
- 1-4 413c:301a: AppleUSBHostCompositeDevice matched by bDeviceClass=0x0, bDeviceSubClass=0x0
- 2-2 0781:5583: AppleUSBHostCompositeDevice matched by bDeviceClass=0x0, bDeviceSubClass=0x0

### ACPI devices

| Path | IDs | Class | Name | Driver | Ours | Status |
|---|---|---|---|---|---|---|
| \_SB_.PCI0 | PNP0A08 PNP0A03 | PCI Express root |  | `AnathemaPCIRoot` (acpi, score 5000) [ours] | yes | ok |
| \_SB_.PWRB | PNP0C0C | power button |  | — |  | none (not needed) |
| \_SB_.PCI0.LPCB.HPET | PNP0103 | HPET |  | — |  | none (not needed) |
| \_SB_.PCI0.LPCB.RTC_ | PNP0B00 | RTC |  | — |  | none (not needed) |
| \_SB_.AMW0 | PNP0C14 | WMI |  | — |  | none (not needed) |

- \_SB_.PCI0 PNP0A08 PNP0A03: AnathemaPCIRoot matched by IONameMatch PNP0A03

### Started without a device

- `AnathemaPlatform` (acpi, on IOPlatformExpertDevice ACPI) [ours]
- `AnathemaAMFI` (amfi, on IOResources IOKit) [ours]

## What if: RAID mode, Intel I219-V, a GeForce GTX 745

Some XPS 8900s shipped with the SATA controller in RAID mode and a discrete GPU. A quick `lspci -nn`-style check of
those variants (plus an I219-V, which other boards with this PCH use) against the same image:

```
00:17.0 RAID bus controller [0104]: Intel Corporation SATA Controller [RAID mode] [8086:2822] (rev 31)
00:1f.6 Ethernet controller [0200]: Intel Corporation Ethernet Connection (2) I219-V [8086:15b8] (rev 31)
01:00.0 VGA compatible controller [0300]: NVIDIA Corporation GM107 [GeForce GTX 745] [10de:1382] (rev a2)
```

| BDF | IDs | Class | Name | Driver | Ours | Status |
|---|---|---|---|---|---|---|
| 00:17.0 | 8086:2822 | 0104.. RAID | Intel Corporation SATA Controller [RAID mode] | `AppleAHCI` (AppleAHCIPort, score 800) |  | ok |
| 00:1f.6 | 8086:15b8 | 020000 Ethernet | Intel Corporation Ethernet Connection (2) I219-V | `AnathemaEM` (em, score 1000) [ours] | yes | ok |
| 01:00.0 | 10de:1382 | 030000 VGA | NVIDIA Corporation GM107 [GeForce GTX 745] | `AnathemaFB` (fb, IOFramebuffer, score 60000) [ours] | yes | ok |

- 00:17.0 8086:2822: AppleAHCI matched by IOPCIPrimaryMatch
- 00:1f.6 8086:15b8: AnathemaEM matched by IOPCIMatch
- 01:00.0 10de:1382: AnathemaFB matched by IOPCIClassMatch; lower in line: IONDRVFramebuffer (score 20000), IONDRVFramebuffer (score 0)

## Every kext we have

The same inventory against the whole 26C60 KDK plus all of `tools/m27/kext` as if they were one image. This is not a
bootable set; it shows what building more of our kexts in would change. Apple's `AppleUIOPCI` (score 5000, any
Ethernet class device) would win over our Ethernet drivers if it were ever linked in, and the LPSS drivers' wide
device-id masks also match the xHCI and the PMC (their `probe()` turns those down).

### PCI

| BDF | IDs | Class | Name | Driver | Ours | Status |
|---|---|---|---|---|---|---|
| 00:00.0 | 8086:191f (1028:06b9) | 060000 host bridge | Intel Xeon E3-1200 v5/E3-1500 v5/6th Gen Core Processor Host Bridge/DRAM Registers | — |  | none (not needed) |
| 00:02.0 | 8086:1912 (1028:06b9) | 030000 VGA | Intel Skylake-S GT2 [HD Graphics 530] | `AnathemaFB` (fb, IOFramebuffer, score 60000) [ours] | yes | ok |
| 00:14.0 | 8086:a12f (1028:06b9) | 0c0330 USB xHCI | Intel 100/C230 Series Chipset Family USB 3.0 xHCI Controller | `AppleUSBXHCIPCI` (AppleUSBXHCIPCI, score 0) |  | ok |
| 00:14.2 | 8086:a131 (1028:06b9) | 118000 signal processing | Intel 100/C230 Series Chipset Family Thermal Subsystem | — |  | none (not needed) |
| 00:16.0 | 8086:a13a (1028:06b9) | 078000 communication | Intel 100/C230 Series Chipset Family MEI #1 | — |  | none (not needed) |
| 00:17.0 | 8086:a102 (1028:06b9) | 010601 SATA | Intel Q170/Q150/B150/H170/H110/Z170/CM236 Chipset SATA Controller [AHCI Mode] | `AppleIntelPchSeriesAHCI` (AppleAHCIPort, score 2000) |  | ok |
| 00:1c.0 | 8086:a110 (1028:06b9) | 060400 PCI bridge | Intel 100/C230 Series Chipset Family PCIe Root Port #1 | `IOPCI2PCIBridge` (IOPCIFamily, score 0) |  | ok |
| 00:1c.3 | 8086:a113 (1028:06b9) | 060400 PCI bridge | Intel 100/C230 Series Chipset Family PCIe Root Port #4 | `IOPCI2PCIBridge` (IOPCIFamily, score 0) |  | ok |
| 00:1f.0 | 8086:a144 (1028:06b9) | 060100 ISA bridge | Intel H170 Chipset LPC/eSPI Controller | — |  | none (not needed) |
| 00:1f.2 | 8086:a121 (1028:06b9) | 058000 memory | Intel 100/C230 Series Chipset Family PMC | `AppleIntelLpssGspi` (AppleIntelLpssGspi, score 100) (maybe) |  | maybe |
| 00:1f.3 | 8086:a170 (1028:06b9) | 040300 HD Audio | Intel 100/C230 Series Chipset Family HD Audio | `AnathemaHDADevice` (hda, score 1000) [ours] | yes | ok |
| 00:1f.4 | 8086:a123 (1028:06b9) | 0c0500 SMBus | Intel 100/C230 Series Chipset Family SMBus | `AppleSMBusPCI` (AppleSMBusPCI, score 1000) |  | ok |
| 02:00.0 | 168c:003e (1a56:1535) | 028000 network | Qualcomm Atheros QCA6174 802.11ac Wireless Network Adapter | — |  | **MISSING** |
| 03:00.0 | 1969:e0a1 (1028:06b9) | 020000 Ethernet | Qualcomm Atheros Killer E2400 Gigabit Ethernet Controller | `AppleUIOPCI` (AppleUIO, score 5000) |  | ok |

- 00:02.0 8086:1912 (1028:06b9): AnathemaFB matched by IOPCIClassMatch; lower in line: IONDRVFramebuffer (score 0)
- 00:14.0 8086:a12f (1028:06b9): AppleUSBXHCIPCI matched by IOPCIClassMatch; also: AnathemaUSBMap (usbmap, sets the port map in probe(), never attaches); lower in line: AppleIntelLpssGspi (score 100); 26 root ports (usb1:usb2:16 usb2:usb3:10); over 15 ports: AppleUSBXHCI keeps 15, the loader's USB map (AnathemaUSBMap) picks which
- 00:17.0 8086:a102 (1028:06b9): AppleIntelPchSeriesAHCI matched by IONameMatch pci8086,a102 (compatible); lower in line: AppleAHCI (score 800)
- 00:1c.0 8086:a110 (1028:06b9): IOPCI2PCIBridge matched by IOPCIClassMatch
- 00:1c.3 8086:a113 (1028:06b9): IOPCI2PCIBridge matched by IOPCIClassMatch
- 00:1f.2 8086:a121 (1028:06b9): AppleIntelLpssGspi matched by IOPCIMatch (wide device-id mask 0xc230ffff: probe() decides)
- 00:1f.3 8086:a170 (1028:06b9): AnathemaHDADevice matched by IOPCIClassMatch; codec 10ec:0867 ALC891 (Dell: ALC3861, guess), subsystem 1028:06b9; codec 8086:2809 Skylake HDMI, subsystem 8086:0101; AnathemaHDA drives the codec itself (OpenBSD azalia code, no per-codec matching); 27 has no AppleHDA
- 00:1f.4 8086:a123 (1028:06b9): AppleSMBusPCI matched by IOPCIClassMatch; lower in line: AppleIntelLpssGspi (score 100)
- 03:00.0 1969:e0a1 (1028:06b9): AppleUIOPCI matched by IOPCIClassMatch; lower in line: AnathemaALC (score 1000)

