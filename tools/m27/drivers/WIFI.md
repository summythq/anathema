# Wi-Fi (and Bluetooth) on 27.3 x86

Audit of macOS 27.3 (26C5056a) and the state of Anathema's own driver. Made 2026-12-10.
Nothing here has run on real Wi-Fi hardware.

**2026-12-13:** stages 2 to 6 are done for the AX200 and work on an emulated card in QEMU (still no real
hardware): `tools/m27/kext/AnathemaWiFi` (stage 5) and `tools/m27/kext/AnxWiFi80211` (stage 6). Their
[README](../kext/AnxWiFi80211/README.md) has the build, the tests and the limits. The table below is the original plan.

## 1. Kernel side (27.3 Intel KDK)

All of these have an x86_64 slice.

| Kext | Notes |
|---|---|
| IO80211Family 1200.13.1 | 19.6 MB (fat). The modern Skywalk based family. Links into our collection (tested) |
| IOSkywalkFamily | the packet queue layer IO80211Family is built on. Links (tested) |
| corecapture | logging, a dependency |
| AppleBCMWLANCoreMac, AppleBCMWLANBusInterfacePCIeMac, AppleOLYHALMac | Apple's Broadcom driver for T2 Macs, x86_64 only. Matches `pci14e4,4425` (BCM4364 family), a part soldered to Mac boards |
| BCMWLANFirmware4364/4378/4387/4388 Hashstore | firmware hashes for the above |
| IOBluetoothFamily 9.0.0 | HCI controller, L2CAP, HID. `IOBluetoothHCIController` matches on `IOResources` |
| IOBluetoothHIDDriver, AppleBluetooth{Multitouch,Remote,HIDKeyboard,HIDMouse} | HID over Bluetooth |

Not there: AirPortBrcmNIC (the BCM4360/4352 cards hackintosh users buy), any Intel, Realtek or MediaTek Wi-Fi
driver, and the old BroadcomBluetoothHostController and USB transport kexts. So **no stock 27.3 kext drives a Wi-Fi
card you can put in a PC**. We have to write the driver.

## 2. Userspace

Frameworks are in the x86 shared cache (Rosetta cryptex), so they need nothing: CoreWLAN, CoreWiFi, Apple80211,
WiFiPeerToPeer, EAP8021X, IOBluetooth, CoreBluetooth, MobileBluetooth.

| Program | 27.3 x86_64? | How |
|---|---|---|
| bluetoothd, BlueTool, wifianalyticsd, configd | yes | use 27.3's own |
| airportd, WiFiAgent, wifip2pd, wifiFirmwareLoader | no (arm64e) | m27aot |
| bluetoothuserd, bluetoothaudiod, BluetoothUIServer, Bluetooth settings appex | no | m27aot |

`wifid` does not exist on macOS (it is iOS). `airportd` is the daemon that matters.

`tools/m27/r273/no_tahoe_inventory.tsv` (no-tahoe branch) lists all of the m27aot ones as building. That is a
compile result only: airportd and WiFiAgent have never run as m27aot builds. `guest/apply.sh` currently disables
bluetoothd (no controller in QEMU).

## 3. Chips

From general market knowledge, not measured on Anathema users.

| Chip | Where it shows up | PCI id (8086:) | Firmware family |
|---|---|---|---|
| AX200 | desktop PCIe cards, AMD boards | 2723 | 22000, `cc-a0` |
| AX201 | onboard, 10th to 13th gen Intel (needs the CPU's CNVi) | 06f0 a0f0 34f0 43f0 | 22000 |
| AX210 | newer desktop cards | 2725 | AX210, `ty-a0` + PNVM |
| AX211 | onboard, 12th gen and newer, CNVi | 51f0 54f0 7a70 7af0 | AX210 |
| 9260 / 9560 | 2018 era cards and laptops | 2526, 9df0 a370 | 9000 |
| 8265 / 7260 / 7265 | older laptops and cards | 24fd, 08b1, 095a | 8000 / 7000 |

Realtek (RTL8822CE, 8852BE) and MediaTek (MT7921/MT7922) are common in laptops and recent AMD boards. Each is a
separate driver. Anathema's own MediaTek backend is described above; Realtek rtw89 parts are handled by an opt-in
third-party driver, see section 9.

## 4. Path

### Front end: IO80211, in stages

IO80211Family is present, so the target is an IO80211 controller (native menu bar item, Settings pane, keychain,
roaming). What that costs, read from the 27.3 binary:

| Class to subclass | vtable slots | pure virtual |
|---|---|---|
| IO80211Controller | 465 | 12 |
| IO80211InfraInterface | 478 | 1 |
| IO80211InfraProtocol | 684 | 207 |

There are no public headers. The `apple80211_*` structure layouts have to be recovered from Apple's own x86 client,
AppleBCMWLANCoreMac, which is in the KDK (634 get/set handlers). That makes it tractable and slow. itlwm is
GPL and third party, so neither its code nor its headers are used.

The hardware core (below) is front end independent. If the IO80211 front end stalls, the fallback is the same core
behind IOEthernetController plus a small scan/join tool: the card looks like Ethernet to macOS. That gives working
internet with no airportd and is also the quickest way to debug the core, so it is a reasonable first milestone.

### Hardware core: AX200 first

AX200 first: a cheap PCIe card that fits any desktop, one firmware file, "context info" boot, no PNVM. AX210 is
next (context info gen3 + PNVM), then 9000/8000/7000 (older DMA boot). References for the hardware interface only:
Linux iwlwifi and OpenBSD iwx. No code is copied.

| Stage | What | Testable without a card |
|---|---|---|
| 1 (done) | probe: match, map BAR0, read hw_rev and rf_id | yes, mock device in QEMU |
| 1 (done) | `.ucode` parser | yes, host test on the real file |
| 2 | reset, NIC ready, context info, load firmware, receive ALIVE | no |
| 3 | command queue, RX queues, NVM info, MAC address, scan | no |
| 4 | station: auth, association, WPA2-PSK (CCMP in hardware), data path | partly (key derivation has test vectors) |
| 5 | IOEthernetController front end + join tool | partly |
| 6 | IO80211 front end + airportd under m27aot | framework yes, radio no |

Stages 4 to 6 are the bulk of the work. For scale, OpenBSD's iwx driver alone is on the order of ten thousand
lines, before WPA and before any macOS glue.

## 5. Firmware

`tools/m27/drivers/wifi/fetch_firmware.py OUTDIR` downloads from linux-firmware release 20261124 and checks SHA-256.
Licence (`LICENCE.iwlwifi_firmware`): redistribution in unmodified binary form is allowed with the licence text;
reverse engineering is forbidden; the patent grant only covers use with an OSI licensed operating system. macOS is
not one, so that patent grant does not reach this use. Fetching at install time and not shipping the blob keeps
Anathema from redistributing it. How the kext gets the file at run time is open (stage 2).

## 6. Bluetooth

Intel Wi-Fi cards carry Bluetooth as a separate USB device (M.2 cards need the USB header cable on desktops).
IOBluetoothFamily and bluetoothd are both available for x86, but 27.3 has no USB HCI transport kext in the KDK:
on current Macs the controller sits on PCIe or UART. Still to find out:

1. what `IOBluetoothHCIController` / bluetoothd expect from a transport (bluetoothd's logs name "USB Transport"
   and "PCIe Transport", so the USB path may still exist in userspace);
2. Intel's controller needs its own firmware upload over USB before it behaves as a normal HCI device.

So Bluetooth is a second driver (USB HCI transport + Intel firmware upload), to start after Wi-Fi stage 3. A USB
dongle does not avoid the transport work.

## 7. Code and how to test

- `tools/m27/kext/AnxWiFi80211/` (native Wi-Fi interface) and `tools/m27/kext/AnathemaWiFi/` (chip backend, and the
  Ethernet-style front end: the bring-up and fallback driver, and the smallest example for porting another card).
  `tools/m27/kext/AnathemaWiFi/test/run.sh` runs the WPA2 and firmware parser host tests.
- Passwords: boot-args are plain text on the stick and readable by every local user (`sysctl kern.bootargs`), so
  `anxwifi_psk=` and `anx80211_testjoin=SSID:PASSWORD` expose the Wi-Fi password; prefer
  `sudo sysctl -w net.anxwifi.psk=...` after boot, or the native driver's UI. `anxwifi_ctl_anybody=1` lets any local
  user join, leave, power the card and change its MAC. All are opt-in, and the drivers log a warning when they are
  set (details: `tools/m27/kext/AnxWiFi80211/README.md`).
- Stick: `M27_NET=1 M27_WIFI=native` (or `intel`; `1` still means `intel`) on `70-stick.sh` (Mac) or
  `70-stick-portable.sh` (Linux, with `M27_KEXT_LINUX=1` to build the kexts there). Both download the pinned firmware and Intel's licence with
  `wifi/fetch_firmware.py` unless `IWL_FW` names a file, and put the licence next to the stick.
- An emulated AX200 for testing without a card is a patch for QEMU, kept outside this repository because it is GPL: see [docs/qemu-patches.md](../../../docs/qemu-patches.md).

## 8. Hardware to test on

An **Intel AX200 PCIe card** (8086:2723) in the OptiPlex 9020 (it has no Wi-Fi of its own).

## 9. Realtek rtw89 (RTL8852BE-VT and other 10ec cards, M27_WIFI_3P=1)

The PC this was set up for has a **Realtek RTL8852BE-VT** (`10ec:b520`, subsystem `103c:88e9`, HP; Linux's
`rtw89_8852bte`). Anathema's own drivers do not cover Realtek Wi-Fi, so support comes from the opt-in GPLv2
third-party kext `AirPort_RTW89` (`tools/m27/kext/thirdparty-wifi/`, pinned upstream commit
`4e0b29276df9304ff9298647aeef5eb1e8b0518e`; see `NOTICE.md` there). It is never included in default builds or
assets.

- Only the core kext (`AirPort_RTW89.kext`, `com.rtw89.driver`) is built, with the Ethernet fallback front end.
  Upstream's IO80211 front plugin, Lilu bridge and BroadTek are not built: they require OpenCore, Lilu and the old
  `IO80211FamilyLegacy` stack. The core kext registers an Ethernet interface rather than a Wi-Fi one, so System
  Settings and the menu bar cannot scan/join through it.
- The core kext matches `10ec:b851/8852/a85a/b852/b85b/b520/c852/8922/892b/892d/882d/895d` and embeds Realtek's
  firmware for all of them. `tools/m27/drivers/wifi/fetch_firmware_rtw89.py` fetches the pinned linux-firmware
  commit (`d947e4e8e314e9254a1242dc1a5d9cede2cce33d`) with SHA-256 checks; Realtek's
  `LICENCE.rtlwifi_firmware.txt` is copied beside the stick and into the kext bundle.
- Join from boot-args `rtw89_ssid=NAME` and optional `rtw89_psk=PASSPHRASE` (`AirPortRTW89-autojoin.patch`): a
  kernel thread waits for probe, scans for the SSID, joins with WPA2/WPA3-PSK (or open with no password), and stops
  after connecting or five attempts; the driver's rejoin takes over afterwards. `RTW89_SSID` / `RTW89_PSK` in the
  stick environment are passed into `xargs.txt`. Both are plain text on the stick and readable by every local user
  (`sysctl kern.bootargs`); whitespace is not supported in either value. Upstream's `rtw89ctl` can control the core
  kext from macOS after boot but needs a macOS SDK and is not built by the Linux pipeline.
- Build a stick with `M27_NET=1 M27_WIFI_3P=1` (and `M27_KEXT_LINUX=1` on Linux), optionally
  `RTW89_SSID=... RTW89_PSK=...`. Kext builds on Linux use `clang` with the upstream tree's MacKernelSDK headers and
  `anathema-kextld`; no Apple SDK is needed for this driver. An existing firmware directory can be reused with
  `RTW89_FW_DIR=path`, and a pristine upstream checkout with `RTW89_SRC=path`.

Not tested on real silicon: QEMU has no RTL8852BE model, so the kext has only been compiled and linked into a 27.3
collection (and booted without its PCI device present). Wi-Fi UI, scan/join and data traffic on `10ec:b520` remain
unverified here.
