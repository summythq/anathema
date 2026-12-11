# Wi-Fi driver hand-over (branch claude/drv-wifi-6af608, 2026-12-10)

Audit, chip table, path and stages: `tools/m27/drivers/WIFI.md`. Stage 1 code is commit `640c776` (not pushed).

## Done and verified
- Audit of 27.3: IO80211Family and IOSkywalkFamily have x86_64 slices; no stock kext drives a PC Wi-Fi card.
- `.ucode` parser: `tools/m27/kext/AnathemaWiFi/test.sh [file]` passes under ASan/UBSan, synthetic cases and the
  real AX200 `cc-a0-77` file (48 sections).
- `tools/m27/drivers/wifi/fetch_firmware.py OUTDIR` downloads the firmware and licence and checks SHA-256.
- Kext builds. `M27_WIFI=1 M27_WIFI_FAMILY=1` stick build links our kext and 27.3's IO80211Family, IOSkywalkFamily
  and corecapture. Only unresolved symbols: 3 AMFI ones (one from IO80211Family, `AMFIEntitlementGetBool`).

## Built but untested
- **Nothing has been booted.** The queued QEMU run was cancelled before it started a VM.
- Probe on any device (mock or real), IO80211Family loading at boot, and the `AMFIEntitlementGetBool` stub path.
- No firmware load, no network interface, no scan or join. Bluetooth is only scoped (WIFI.md section 6).

## Next steps
1. QEMU boot of the mock stick, one VM at a time. Build:
   `WORK=<dir with target_uuid> KDK_DIR=~/aiyansclaude-work/kdk WIFI_MOCK=1 M27_WIFI=1 M27_WIFI_FAMILY=1 tools/m27/r273/pipeline/70-stick.sh`
   A stick and a one-off runner are already in `debian-lan:/mnt/MediaLibrary/m27pipe/wifi/` (`stick.img`,
   `wifivm.sh`: boots with `-device pci-testdev`, target `../fix273.target.qcow2` with snapshot=on, log `boot.log`).
   Pass: log has `AnathemaWiFi: unknown device (0005) hw_rev=... rf_id=...`, no panic, desktop still comes up.
2. Stage 2: reset, context info, load `cc-a0` firmware, wait for ALIVE. Decide how the kext gets the firmware file.
3. Stages 3 to 6 per WIFI.md.

## Open issues
- No known bugs; nothing has run.
- This branch's `70-stick.sh` still lists the Tahoe KDK first for other kexts. The `no-tahoe` branch fixes that;
  the Wi-Fi block pins its three Apple kexts to 27.3 with `--override`, which stays valid after a merge.
- `70-stick-portable.sh` and `anathema-setup` do not know about `M27_WIFI`.
- Merge note: `70-stick.sh` is also edited by the drv-ethernet branch (small separate block here).

## For a real-hardware test
- Intel AX200 PCIe card (8086:2723) in the OptiPlex 9020.
- Stick built with `M27_WIFI=1` (no `WIFI_MOCK`), booted with serial or on-screen verbose log.
- Only expected result at stage 1: the `AnathemaWiFi: Wi-Fi 6 AX200 (2723) hw_rev=...` line. No Wi-Fi yet.
