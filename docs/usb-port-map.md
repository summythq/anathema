# USB port map

macOS's xHCI driver (AppleUSBXHCI) creates at most 15 root ports per controller and drops the rest
(`AppleUSBXHCI::createPorts: ports limit reached`). Many Intel chipsets have more:

| Chipset | xHCI ports | USB 2 | USB 3 |
| --- | --- | --- | --- |
| 8 and 9 series (Lynx Point-H, Wildcat Point-H, `8086:8c31`, `8086:8cb1`) | 21 | 1-15 | 16-21 |
| 100 to 400 series (Sunrise Point-H and later, e.g. `8086:a12f`) | 26 | 1-16 | 17-26 |

The USB 3 ports come after the USB 2 ones, so with nothing done macOS keeps only USB 2 ports. A USB 3 device in a
blue port still trains its SuperSpeed link on the USB 3 port macOS never created, so it does not fall back to USB 2
and appears nowhere. A USB 3 stick in a blue port then ends in `Still waiting for root device`, while the same stick
in a USB 2 port boots.

## What macOS reads

The loader and the AnathemaUSBMap kext use the device-tree path of `AppleUSBXHCIPCI::createPort`, as found earlier
in this repository ([kext README](../tools/m27/kext/README.md#anathemausbmap-the-loaders-usb-port-map-for-apples-xhci-driver),
[handoff](../tools/m27/drivers/handoff/usb.md)):

- When the controller's IOPCIDevice has an `IOPCIDeviceDeviceTreeEntry`, a port is created only if a child of that
  entry has the port's number in `usb-port-number`. Ports without one are skipped and do not count toward the 15.
- The child's `UsbConnector` sets the port type (0 USB 2 type A, 3 USB 3 type A, 255 internal).
- A port above 15 needs `usb-port-location`, a free number from 1 to 15 for its four bits of the location ID.
  Without it macOS says `createPort: failed to attach or start port 17`.
- 27.3 has no reader for USBMap-style `port-count` + `ports` dictionaries, so a codeless kext with
  `IOProviderMergeProperties` does not help. `port-count` only truncates by index.

The loader writes `IODeviceTree:/anathema-usb/xhci@B,D,F/port@N`, and AnathemaUSBMap points each xHCI's IOPCIDevice
at its node before Apple's driver starts. No Apple binary is patched.

## How the loader picks the ports

On a controller with 15 ports or fewer nothing changes. Above 15 the loader reads the controller's supported-protocol
capabilities (which ports are USB 2 and which are USB 3) and the ACPI port objects under the controller (`_ADR`,
`_UPC`, `_PLD`, in the DSDT and the SSDTs). Then it:

1. drops ports that `_UPC` plainly calls not connectable
2. keeps the ports with a device on them at boot, and the other half of their connector
3. fills the 15 places in this order:
   - every USB 3 port
   - the USB 2 halves of those connectors that are not internal
   - other USB 2 ports that are not internal
   - internal USB 2 ports (`_UPC` type 0xFF, or hidden by `_PLD`), such as Bluetooth, card readers and hubs

The two halves of a connector share a `_PLD` group token and position. Where the tables have no `_PLD`, Intel's names
pair them (`HS03` and `SS03`). Ports with no ACPI node, and ports `_UPC` calls not connectable, go before all others.
Within one group the highest port number goes first.

On Lynx Point and Wildcat Point the firmware may still route the ports to the EHCI controllers when the map is made.
The loader switches them to xHCI only just before macOS starts, so a stick the firmware reads through EHCI is not
seen as in use. Keeping every USB 3 port covers it.

The boot log (`\anathema\boot.log`, the screen and COM1) shows each decision:

```
usb map 00:14.0: MaxPorts 26, protocols [usb2 1+16, usb3 17+10]
usb map 00:14.0: ports in use: 3-4,22
usb map 00:14.0: 26 ACPI port node(s)
usb map 00:14.0: port 12 dropped: _UPC says not connectable
usb map 00:14.0: port 10 dropped: USB2 only, more than 15 ports
usb map 00:14.0: keeping 15 of 26 ports: 1-9,17-22
usb map 00:14.0: map: 1 usb2 HS01, 2 usb2 HS02, ..., 22 usb3 SS06
```

On Intel 8 and 9 series it also logs the port routing it finds (`XUSB2PR`, `USB3_PSSEN`). On real hardware the
loader saves the firmware's DSDT and SSDTs to `\anathema\firmware-acpi\`, where you can check its choice.

## Override: `\anathema\usbmap.txt`

Where a board's ACPI tables are wrong or missing, put a text file on the stick's EFI partition at
`\anathema\usbmap.txt`. One line per controller: the controller, then the ports to keep.

```
# controller by place (bus:device.function, hex)
00:14.0 1-9,17-22
# or by vendor:device id (hex), with connector types
8086:a12f 1-5=usb2,7=usb2,11=internal,17-22=usb3
```

- Ports are 1-based xHCI port numbers, single or as ranges, separated by commas, with no spaces.
- `=TYPE` sets the `UsbConnector` macOS shows for the port. TYPE is a number (decimal or `0x` hex) or a name:
  `usb2` (0), `usb3` (3), `typec-usb2` (8), `typec` (9), `typec-noswitch` (10), `internal` (255). Only 0, 3 and 255
  have been tested.
- Without a type, the type from ACPI is used where there is one.
- `#` starts a comment. The first line that matches a controller wins.
- Only the listed ports are created. List at most 15, or macOS keeps the first 15 of them.
- An override also applies to a controller with 15 ports or fewer.

`\anathema\no-usb-map` turns the map off: macOS then keeps its first 15 ports.

## Finding the right ports

Boot once and read `usb map` in `\anathema\boot.log`. It says how many ports the controller has and which are USB 3.
To find out which physical connector is which port, plug a device into each connector in turn and check
`ioreg -p IOUSB -l -w0 | grep -E "USB Product Name|locationID"`. The hex digit after the controller's two in the
location ID is the port's place (`0x14300000`: port 3), or its `usb-port-location` above 15. On Linux, `lsusb -t` gives the port numbers directly: USB 2 ports
are on the `480M` root hub, USB 3 ports on the `5000M` one, numbered from 1 within each.

## Example: Dell desktop board with a 100 series chipset

The tables of a salvaged Dell desktop board (OEM table `CBX3`; Intel's reference code for Sunrise Point-H,
`PCHV () == SPTH`, an `HDAS` at 1F.3 and an `XDCI` at 14.1) point to a 100 series PCH, most likely the H170 of an
XPS 8900. Its xHCI (`8086:a12f`) has 26 ports: USB 2 1-14, the two USB-R ports 15 and 16, USB 3 17-26. There is no
EHCI, so no port routing. The SSDT `DELL__MT` describes the ports:

| Port | Name | `_UPC` | `_PLD` visible, group | Kept |
| --- | --- | --- | --- | --- |
| 1-10 | HS01-HS10 | connectable | yes, 1-10 | 1-9 |
| 11, 13 | HS11, HS13 | connectable | no (internal) | no |
| 12, 14 | HS12, HS14 | not connectable | no | no |
| 15, 16 | USR1, USR2 (USB-R, AMT redirection) | not connectable | no | no |
| 17-22 | SS01-SS06 | connectable | yes, groups 1, 2, 4, 5, 7, 3 | all |
| 23-26 | SS07-SS10 | not connectable | no | no |

The map keeps all six USB 3 ports, their USB 2 halves (HS01, HS02, HS04, HS05, HS07, HS03), and HS06, HS08 and
HS09. HS10 is the one external USB 2 port that does not fit. If it matters more than HS09, override:
`00:14.0 1-8,10,17-22`.
