# AnathemaGbE hand-off (2026-12-14)

Anathema's [Intel gigabit Ethernet kext](../../kext/AnathemaGbE/) targets I217/I218/I219, 82574L and 82540EM. [Portable step 70](../../r273/pipeline/70-stick-portable.sh) now selects [AnathemaEM](../../kext/AnathemaEM/) with `M27_NET=1`. Add `M27_NET_GBE=1` to reproduce tests of the older driver.

## Diskless controller test

With clang++, ld.lld, Python 3 and QEMU with user networking, run from the repository root

```sh
python3 tools/m27/kext/AnathemaGbE/tests/run.py
```

Set `CXX`, `LD_LLD` or `QEMU` to override the executable paths. The test boots a small x86
guest under TCG, one NIC at a time. The guest uses the kext's `hardware.h` to reset the MAC,
read the station address twice (including a forced EEPROM fallback), negotiate link, set up
DMA and filter interrupts. It sends ARP requests to the isolated user network's gateway.

QEMU 11.1 returned 260 checked replies per NIC on `e1000` (8086:100e) and `e1000e` (8086:10d3).
Both 256-entry rings wrapped. PCI interrupt status asserted after unmask and cleared on
acknowledgement. Reading the cause while masked could consume a pending event on a shared
line, so the driver now checks the interrupt mask first.

The guest does not run IOKit, deliver interrupts to an OS handler or exercise MSI.
## macOS 27.3 in QEMU

The follow-up test of [PR #133](https://github.com/summythq/anathema/pull/133) with main at `45d622f` (hub #738) reported the following results.

- **82540EM, `e1000`** attached with legacy interrupts. The guest obtained a DHCP lease, answered ping, transferred data both ways with matching SHA-256 hashes, cycled the link three times and rebooted.
- **82574L, `e1000e`** showed high latency and stalled downloads both before and after #133. The [plain MSI change in #138](https://github.com/summythq/anathema/pull/138) was tested separately.

Physical 82540EM and PCH hardware still need tests.

## Earlier kext build (28e2af4)
- Compiles against the SDK Kernel.framework headers (only two sign-conversion warnings).
- Links into the 27.3 collection with `M27_NET=1`. `tools/kcbuild.py` now fills reserved vtable slots from the
  parent class (4 IONetworkController slots). The 3 AMFI unresolved symbols left are not from this kext.
- `70-stick.sh` finishes with `M27_NET=1 M27_NET_3P=0`.

## Remaining tests
- Check PCH paths (ULP exit, K1, SWFLAG, PHY access) on a physical controller. [AnathemaEM](https://github.com/summythq/anathema/pull/175) has separate emulated chipset results.
- Verify no competing Apple personality attaches to 8086:10d3 or 8086:100e. Record the driver, interrupt mode, link and transfer checks in the [hardware report](../../../../docs/hardware.md#reporting-your-hardware).
- The optional `M27_NET_3P=1` Realtek path still needs a separate build and test.

## Known gaps
- No TX checksum offload, TSO, jumbo, VLAN tagging, flow control or sleep/wake. Frames are copied.
- Skipped e1000e errata: SPT descriptor-ring flush before reset, SPT TIPG/pointer-gap tuning, I217 10 Mbit EMI value.

## Physical test still needed

On the OptiPlex 9020, record the selected driver and I217-LM PCI ID (`8086:153a`), interrupt mode, link speed, DHCP result and traffic in both directions. Use the [boot report guide](../../../../docs/boot-report.md) and review logs before sharing.
