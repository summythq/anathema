# Driver coverage check

Before a PC is tested, it helps to know which of its devices the boot image has a driver for. The check has two
halves:

1. An **inventory** of the PC's hardware, from one of three places (all write the same text format):
   - the loader itself, when `\anathema\xhwdump` exists on the stick: no second OS needed
   - `tools/hwprobe/hwprobe.sh` on a Linux live USB: the most complete (ACPI device ids and HD Audio codecs too)
   - `tools/hwprobe/hwprobe.ps1` on Windows (not yet tried on a real machine)
2. **`anathema-drvcov`**, which reads the inventory and the kexts of a boot image (`xkc.bin`, or kext folders) and
   lists, per device, the personality IOKit would start, or **MISSING**.

Nothing in either half uses the network. The inventory holds ids, classes, model names and firmware versions, never
serial numbers, UUIDs, asset tags or MAC addresses. Read it before you share it anyway.

## Getting an inventory

### From the loader (`\anathema\hwdump.txt`)

1. Create an empty file `\anathema\xhwdump` on the stick's EFI partition (the FAT one).
2. Boot the stick as usual. Right after it opens the EFI partition, and before it reads the kernel, the loader writes
   `\anathema\hwdump.txt` and prints `hwdump: N pci functions, ...`. The boot then goes on as normal, so the dump is
   there even when the PC never gets further.
3. Take `\anathema\hwdump.txt` from the stick. Delete `xhwdump` if you do not want a new dump on every start.

The loader only reads: PCI config space (all functions of segment 0, through the MCFG window or ports CF8/CFC), the
capability registers of the USB controllers (root port count and, on xHCI, the USB 2 and USB 3 port ranges), the
USB devices the firmware enumerated (device and interface descriptors, product names, the port chain from the
device path), SMBIOS types 0 to 2 (BIOS, system, board: no serial numbers, no UUID), the CPUID brand string and the
36-byte headers of the ACPI tables.

What it cannot see: HD Audio codec ids (reading them means driving the controller), ACPI device ids (`_HID`/`_CID`
need the AML interpreter), ACPI node names of PCI devices, and USB devices the firmware does not enumerate. Many
firmwares only enumerate keyboards, mice and storage, or skip USB completely in a fast-boot mode, so a USB device
missing from the dump is not proof that it is not there. USB root ports are numbered like the xHCI numbers them
(the numbers `\anathema\usbmap.txt` uses); Linux numbers the ports of its USB 3 root hub from 1 again.

### From Linux (`hwprobe.sh`)

Boot any Linux live USB (Ubuntu, Fedora, Debian: anything with `/sys`), copy `tools/hwprobe/hwprobe.sh` to it and run

```sh
sudo sh hwprobe.sh            # writes ./hwprobe.txt
```

It is POSIX `sh` and reads `/sys`, `/proc` and the output of `lspci` and `lsusb` when they are installed. Without
root it still works, but leaves out the ACPI table headers. On top of what the loader collects it records the ACPI
path of each PCI device (IOPCIFamily names a device after its ACPI node, and some personalities match that name),
the HD Audio codecs (`/sys/class/sound/hwC*D*`), the ACPI devices with their `_HID` and `_CID`, the Linux driver of
each device and a copy of `lspci -nnvk`, `lsusb` and `lsusb -t` with lines that could hold a serial number dropped.

### From Windows (`hwprobe.ps1`)

```powershell
powershell -ExecutionPolicy Bypass -File hwprobe.ps1     # writes .\hwprobe.txt
```

It reads Windows' device list (PCI, USB, HD Audio, ACPI), SMBIOS model names and ACPI table headers. Device
instance ids are used to link interfaces to devices but are never written, because a USB device's instance id can
be its serial number. Windows gives no USB controller port counts and only the first table of each ACPI signature.

### Plain `lspci`

`anathema-drvcov` also reads `lspci -nn` and `lspci -nnvk` output as it is. Plain `-nn` has no subsystem ids and no
programming interface; the tool guesses the latter from the name (`xHCI`, `AHCI`, `NVMe`) and marks matches that
depend on it as "maybe".

## Running the check

```sh
cargo run -p anathema-kc --bin anathema-drvcov -- hwprobe.txt --kc /path/to/esp/anathema/xkc.bin \
    --also "$KDK/System/Library/Extensions" --also tools/m27/kext
```

- `--kc xkc.bin`: the boot image. The tool reads the prelink info at the end of the collection, so it sees exactly the
  kexts and personalities that were linked (including our `ext_ovr` personality changes).
- `--kexts DIR` (repeatable) instead of `--kc`: kext folders as the boot image, for a collection not linked yet.
  Bundles (`*.kext`) are found anywhere below the folder; a folder with an `Info.plist` directly inside (our
  `tools/m27/kext/*` sources) counts as a kext too. The first bundle id found wins.
- `--also X` (repeatable): kexts that are not in the image (a KDK's Extensions folder, `tools/m27/kext`, another
  `xkc.bin`). For a device with no driver the report then says which of these would match, ours first.
- Device names come from a local `pci.ids` / `usb.ids` (`--pci-ids`, `--usb-ids`, or the copies in
  `/usr/share/hwdata`, `/usr/share/misc`). Nothing is downloaded. `--no-ids` leaves names out.
- `-o FILE` writes the Markdown report to a file.

The report has a summary, a "notable devices" list (GPU with its framebuffer and accelerator, network, storage,
audio), and tables for PCI, USB and ACPI devices: the winning personality per match category with its kext, probe
score and an "ours" flag for `net.summyt.*` kexts, then a status:

| Status | Meaning |
| --- | --- |
| ok | a personality matches |
| maybe | it matches only if something the inventory cannot show holds (an `IOPropertyMatch`, a missing id) |
| **MISSING** | no driver, and the device matters: storage, network, display, audio, USB, wireless, SD, I2C on a PC with I2C HID devices |
| none (not needed) | no driver, and macOS has none on any Mac either: host and ISA bridges, SMBus, thermal, ME, PMC |

## How matching is decided

The tool follows IOKit's passive matching, from the matching keys only. A driver's `probe()` can still turn a device
down (AnathemaFB, for example, drives only the GPU generations it knows), and it cannot know what a kext does at run
time. A personality must have the provider class of the nub: `IOPCIDevice`, `IOUSBHostDevice`/`IOUSBHostInterface`,
`IOACPIPlatformDevice`, or `AppleVirtIOTransport` for virtio devices behind `AppleVirtIOPCITransport`.

- **PCI** (as IOPCIFamily's `matchKeys`/`pciMatchNub`): each key holds `value[&mask]` hex words, one matching word is
  enough, all keys present must match. `IOPCIMatch` compares config dword 0x00 (device id over vendor id) and then
  dword 0x2c (subsystem), `IOPCIPrimaryMatch` only 0x00, `IOPCISecondaryMatch` only 0x2c, all with mask `ffffffff`
  by default; `IOPCIClassMatch` compares dword 0x08 (class, subclass, programming interface over the revision) with
  mask `ffffff00` by default. Values are read like C's `strtoul(…, 16)` and cut to 32 bits, as IOPCIFamily does.
- **IONameMatch** (string or array) is compared with the nub's name and `compatible` strings; a trailing `*` matches
  a prefix. A PCI device is named after its ACPI node (`GFX0`, `XHC`) when it has one, else by the Open Firmware
  class name (`display`, `pci-bridge`, `ethernet`) or `pciVVVV,DDDD`; `compatible` holds `pciSSSS,ssss` (subsystem),
  `pciVVVV,DDDD` and `pciclass,CCCCCC`. Only the Linux probe knows the ACPI node, so for loader and lspci inventories
  a GPU is assumed to have none.
- **USB**: every USB key in the personality must equal the device's value: `idVendor`, `idProduct` (masked by
  `idProductMask`, or listed in `idProductArray`), `bcdDevice`, the device and interface class keys,
  `bInterfaceNumber`, `bConfigurationValue` (taken as 1) and `USBSpeed` (USB 3.0 is 4). `*` matches anything. A class
  match on a vendor-specific (`ff`) interface needs `idVendor`, as in the USB class matching rules. IOUSBHostFamily is
  not open source: the ranking (more specific keys first, then the probe score) follows the documented USB matching
  order, not its code.
- **ACPI**: `IONameMatch` against the device's `_HID` and `_CID`s.
- `IOPropertyMatch`, `IOPropertyExistsMatch`, `IOParentMatch`, `IOPathMatch`, `IOLocationMatch` and resources other
  than those every boot publishes (`IOKit`, `IOBSD`, `ACPI`, ...) cannot be checked from an inventory; a match that has
  them is "maybe", with the keys listed.
- **Winner**: per `IOMatchCategory` (default `IODefaultMatchCategory`) the highest `IOProbeScore` is probed first; the
  others in that category are listed as "lower in line". A GPU can therefore have a framebuffer (`IOFramebuffer`), an
  accelerator (`IOAccelerator`) and an `AppleGraphicsDeviceControl` driver at once.
- Personalities that only probe or merge properties are listed as "also", never as the driver: `AnathemaUSBMap`
  (sets the USB port map in `probe()` and never attaches) and the USB property-merge personalities. Known `probe()`
  conditions are applied where the plist is wider than the driver: `AppleUSBCDCCompositeDevice` only takes devices with
  a CDC interface.

Some things are added as notes instead of matches: xHCI controllers with more than 15 root ports (Apple's driver
keeps 15, the loader's USB map picks which), HD Audio codecs (27 has no AppleHDA; AnathemaHDA drives the codec
itself, without per-codec matching), and PS/2 devices, which AnathemaPS2 finds from `IOResources` rather than by
matching an ACPI device.

## Examples

- [Dell XPS 8900 (guessed inventory)](examples/driver-coverage-dell-xps8900-guess.md): an H170 / Sunrise Point-H
  desktop with DSDT table id `CBX3`, built from public data until the real inventory arrives
  (`tools/hwprobe/fixtures/dell-xps8900-guess.txt`).
- `tools/hwprobe/fixtures/qemu-q35-xboot.txt`: a real loader dump of a QEMU q35 machine with xHCI, EHCI, HD Audio,
  e1000e, virtio-net, virtio-sound, RTL8139 and NVMe.
