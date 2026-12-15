# AnathemaGbE hand-off (2026-12-14)

Anathema's [Intel gigabit Ethernet kext](../../kext/AnathemaGbE/) targets I217/I218/I219, 82574L and 82540EM.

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
Physical 82540EM, PCH hardware and a macOS 27.3 boot with this revision remain untested.

## Earlier kext build (28e2af4)
- Compiles against the SDK Kernel.framework headers (only two sign-conversion warnings).
- Links into the 27.3 collection with `M27_NET=1`. `tools/kcbuild.py` now fills reserved vtable slots from the
  parent class (4 IONetworkController slots). The 3 AMFI unresolved symbols left are not from this kext.
- `70-stick.sh` finishes with `M27_NET=1 M27_NET_3P=0`.

## Remaining tests
- PCH paths (ULP exit, K1, SWFLAG, PHY access) cannot be tested in QEMU at all.
- `M27_NET_3P=1` path (Realtek only now) was not rebuilt after the edit.
- `70-stick.sh` no longer adds IntelMausiEthernet, so I219 machines now depend on this untested driver.

## Next steps
1. QEMU test, prepared on debian: `cd /mnt/MediaLibrary/m27pipe/gbe && ./run.sh` (waits for the VM slot, netpc
   overlay, e1000e, packet capture `gbe.pcap`, serial `gbe.log`). It uses the `xkc.bin`, `xkernel`, `BOOTX64.EFI`
   copied there at 21:37, so recopy them after any rebuild. Guest commands: `./cmd.sh ID < script.sh`.
2. Repeat with `-device e1000`. Look for the AnathemaGbE model and interrupt mode
   (`legacy interrupt` for 82540EM), `link up` in `gbe.log`, DHCP in `gbe.pcap`, then
   `ifconfig en0`, `ping 10.0.2.2` and `curl` from the guest.
3. Check no Apple personality competes for 8086:10d3 or 8086:100e.
4. Update the Ethernet line in `tools/m27/r273/RELEASE-NOTES.md` (still says IntelMausi). No kext README yet.

## Known gaps
- No TX checksum offload, TSO, jumbo, VLAN tagging, flow control or sleep/wake. Frames are copied.
- Skipped e1000e errata: SPT descriptor-ring flush before reset, SPT TIPG/pointer-gap tuning, I217 10 Mbit EMI value.

## Real-hardware test (OptiPlex 9020, I217-LM 8086:153a), after QEMU passes
- Rebuild from the merged branch: `WORK=<dir with target_uuid> KDK_DIR=$HOME/aiyansclaude-work/kdk M27_NET=1
  M27_NET_3P=0 bash tools/m27/r273/pipeline/70-stick.sh`.
- Replace only `\anathema\xkc.bin` on the native stick's ESP with `<WORK>/stick/xkc.bin` (keep a backup).
- Current build, from this branch alone: `~/aiyansclaude-work/m27pipe/work-gbe/stick/xkc.bin`.
- The installed system needs the NECP and netdetect daemons from `guest/apply.sh`; use a current loader (lockdown
  mode patch).
- Evidence to collect: `\anathema\report.txt` and the kernel log on the ESP, lines starting `AnathemaGbE:`.
