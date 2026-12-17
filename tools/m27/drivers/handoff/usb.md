# drv-usb hand-over (2026-12-10)

Branch `claude/drv-usb-2309d2`, based on `9f7696e`, not pushed. The goal: USB on real PCs running 27.3. Two problems
were seen on the OptiPlex 9020 (xHCI 8086:8c31): the 15-port limit and a ~25 s + ~5 s stall at XHC start.
Evidence: `~/aiyansclaude-work/m27pipe/native/kprev.log` lines 244, 382 and 454.

## Findings (from the 27.3 KDK, x86_64 slices; disassembly in the scratchpad was not kept)
- The 15-port limit is hard-coded: `AppleUSBXHCI::createPorts` +0x516 `cmp eax,0xf`.
  - It keeps the first 15 created ports in xECP protocol order. No property raises it.
  - 27.3 has no reader for USBMap-style `ports` dictionaries (no "ports" string in AppleUSBXHCI or IOUSBHostFamily).
    `port-count` only truncates by index.
- The workable lever is the device-tree path in `AppleUSBXHCIPCI::createPort` (0x3d36).
  - If the provider IOPCIDevice has an IORegistryEntry in `IOPCIDeviceDeviceTreeEntry`, a port is created only when
    a DT child has a 4-byte `usb-port-number` equal to the port number. Otherwise createPort returns NULL (0x3f93 / 0x431c).
  - NULL ports don't count toward 15 (createPorts +0x534).
  - The child goes to `AppleUSB20/30XHCIPort::withDeviceMemory`, and `UsbConnector` sets the port type.
- The ~5 s wait: `AppleUSBHostResourcesTypeC::probe` waits 5 s (`0x12A05F200` ns) for `nameMatching("product")`.
  - Every `AppleUSBHostPort::start` waits forever for AppleUSBHostResources.
  - The r273 stick KC (`70-stick.sh`) still had that personality. The installer (`anathema-setup`, upstream #31) already drops it.
- The ~25 s spin was not explained by any AppleUSBXHCI loop (all bounded at ≤100 ms, IOSleep-based).
  - Best hypothesis: firmware SMI time. USBLEGCTLSTS 0x40002001 left SMIs enabled, and Apple never clears them.
  - The loader handoff in 8e4d532 clears them. `boot.log` from try4 shows the firmware released in 1 ms with control
    0x0, but there is no kernel log from that boot, so it is unconfirmed.

## Done, unit-tested only (no boot yet)
- Loader `crates/anathema-xboot/src/usbmap.rs` (+ main.rs, dt.rs):
  - an AML walker for `_ADR`/`_UPC`/`_PLD`, including Intel `GUPC`/`TUPC` and Method-local packages
  - xHCI protocol caps and port selection, writing `IODeviceTree:/anathema-usb/xhci@B,D,F/port@N`
  - overrides: `\anathema\usbmap.txt` (`00:14.0 1-6,16-21`) and `\anathema\no-usb-map`
  - on native boots it keeps a copy of the DSDT/SSDTs in `\anathema\firmware-acpi\`
  - logs `usb map ...` lines to `boot.log`
  - `cargo test -p anathema-xboot`: all pass (14 new). The UEFI build is clean.
  - The parser was checked against the hand-built QEMU SSDT: it keeps 1-4, 16-20 and 23 of 30, as designed.
- Kext `tools/m27/kext/AnathemaUSBMap/` (Anathema's own code, probe-only, score 100000). It sets
  `IOPCIDeviceDeviceTreeEntry` from the loader's node. It builds clean.
- `70-stick.sh` / `70-stick-portable.sh` build the kext into the KC and drop `AppleUSBHostResourcesTypeC`,
  `TypeCBPC` and `AppleBusPowerController`.
  - Verified in the produced xkc.bin: the TypeC personality is absent, the AnathemaUSBMap personality is present,
    and the same 3 AMFI unresolved symbols remain.
- Docs: `tools/m27/kext/README.md` (AnathemaUSBMap section).

## Built, untested
- Test stick, made with the real `70-stick.sh` from this branch:
  - built at `/private/tmp/claude-501/s/362541100424/scratchpad/m27work/stick/stick.img` (scratch, may vanish)
  - staged as debian `/mnt/MediaLibrary/m27pipe/usbm.stick.img` + `usbm.target.qcow2`, an overlay on `fix273.target.qcow2`
    (boot-uuid 117AD55B-698C-4DC9-BD99-2B66D567A99E)
- QEMU runner and SSDT on debian: `/mnt/MediaLibrary/m27pipe/usbvm.sh`, `usbmap-ssdt.aml` (generator:
  scratchpad `mkssdt.py`).
  - The runner uses a 30-port qemu-xhci at 00:14.0 (SS 1-15, USB2 16-30), the keyboard and mouse on USB2 ports 18/19,
    a second keyboard on 27 (meant to be dropped), and host-timestamped serial.
- The VM never ran: the host was busy, then this session was merged.

## Next steps
1. On debian, when no VM runs: `cd /mnt/MediaLibrary/m27pipe && ./usbvm.sh usbm 480 ssdt`. Then check `usbm-boot.log`:
   - `usb map 00:14.0: ... keeping 10 of 30 ports: 1-4,16-20,23`
   - `AnathemaUSBMap: 00:14.00: 10 root ports`
   - no "ports limit reached"
   - QEMU USB Keyboard and Mouse enumerate (they are on ports 18/19, which the default first-15 never creates)
   - no keyboard from port 27
   - the time from XHC start to createPorts is well under 5 s
2. Baseline run with `\anathema\no-usb-map` (mcopy it onto a copy of the stick): expect "ports limit reached" and no keyboard.
3. Run without `ssdt`: no ACPI means USB3 is dropped first, keeping USB2 16-30.
4. Merge with `claude/no-tahoe-550e55` (commit 0aaa9f8 changes the same kcbuild lines in 70-stick.sh: 27.3 kexts first).
   Re-check that the 27.3 IOUSBHostFamily behaves the same (the findings above are from 27.3).
5. If the 30-port test fails at the DT path, check the AppleUSB20XHCIPort DT-entry handling first.

## Real-hardware test (OptiPlex 9020)
- Install on the stick's ESP:
  - `EFI/BOOT/BOOTX64.EFI` (this branch's loader)
  - `anathema/xkc.bin` (from this branch's `70-stick.sh`)
  - nothing else changes (same xkernel, xcp*, xmark, xargs)
- Keep `anxlog=1` so the next boot captures `kernel-prev.log`.
- Bring back:
  - `\anathema\boot.log` (`usb map` lines)
  - `\anathema\firmware-acpi\*.aml` (the DSDT, so the parser can be checked against the real `_UPC`)
  - `\anathema\kernel-prev.log`. Look for: no fail-safe spin, no `pmDriverCallout ... XHC`, no "ports limit reached",
    and SSP ports present.
- If the map picks wrong ports, `\anathema\usbmap.txt` overrides them without a rebuild.
