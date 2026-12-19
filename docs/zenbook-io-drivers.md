# Zenbook S16 (UM5606WA): Bluetooth, USB-C, sound, webcam

Status 2026-12-19. Everything below is host code and host tests. **Nothing has run on the laptop.** Each kext is off
unless its boot-arg is set. IDs come from the 26C62 native boot logs (`26C62-step40-evidence`) and the saved ACPI tables.

| Part | Identity (from the logs / ACPI) | State |
|---|---|---|
| Bluetooth | USB 13d3:3608 "Wireless_Device", root port 00100000, USB 2, enumerates and gets configuration 1 | `AnathemaBT`: firmware download and BT-on over USB control transfers. `anbt=1` reads ids only, `anbt=2` downloads and enables |
| USB-C | `\_SB.UBTC` (_HID USBC000, _CID PNP0CA0), connectors CR01 and CR02, UCSI mailbox 0x30 bytes, EC-backed _DSM | `AnathemaUCSI`: port status, PD contract, partner type, alt-mode flag. `anucsi=1`. Read-only, no role swaps |
| Speakers | four CS35L56 amps (ACPI CSC3556 under I2CB, addresses 0x30-0x33, reset GPIO 9, irq GPIO 11), subsystem 1043:1df3 | tuning parser + amp bring-up model in `AnathemaHDA/cs35l56/`. Not wired into a kext yet (see below) |
| Microphone | digital mics on the AMD ACP (1022:15e2, 196:0:5), ACPI `acp-audio-*` properties on ACP_/HDA0 | not started: needs an ACP PDM driver, a larger job than the rest |
| Webcam | USB 3277:0059 "ASUS FHD webcam" (Shinetech) at 81100000, plus ASUS IR camera, Camera HID and Camera DFU interfaces | nothing to build yet, see below |

## Bluetooth
- `AnathemaBT/btmtk_wmt.h`: the firmware container (header 32, descriptor 64, 64-byte section map entries), WMT frames over
  HCI opcode 0xfc6f, event states, the Linux btmtk call order (per-section header with up to 20 PROGRESS polls, 250-byte
  chunks flagged start/continue/end, 120 ms settle, reset option register 0x74011890, FUNC_CTRL on) and the USB request
  forms (class request 0x20/0 out, vendor 0xC0/1 value 0x30 in for the event, 0x63 register reads).
- Tests run the loader against a model of the chip and against the **real** `BT_RAM_CODE_MT7925_1_1_hdr.bin` from
  linux-firmware (sha256 0216cdfa...b6f9, 448559 bytes, 5 sections, 1793 data packets), byte for byte.
- Firmware is not committed. `fw_blob.py` refuses any file whose SHA-256 is not pinned. Build with
  `M27_MT7925_BT_FW=/path/to/BT_RAM_CODE_MT7925_1_1_hdr.bin ./build.sh`. Licence: linux-firmware (redistributable, check `THIRD_PARTY.md` before shipping).
- Open: Apple's own USB Bluetooth transport must take the interface afterwards. The chip's HCI endpoint layout is unverified,
  and the stick sets `bluetoothd` off today (`m27_apply.rs`), so a test needs that undone. On macOS 26+ third-party controllers may be refused by the system's Bluetooth stack no matter what this loader does.
- Do not use `anbt=2` while `anmtprobe=1` is on: both match 13d3:3608.

## USB-C
- `AnathemaUCSI/ucsi.h`: UCSI 1.x command loop over the ACPI mailbox (`_DSM` function 1 writes control and message-out,
  function 2 reads CCI and message-in), capability and connector parsing, PD contract (RDO position picked from the partner's PDO, volts and amps),
  `_CRS` parser for the mailbox address. Model test covers a 65 W charger on port 1 and a DP monitor on port 2, error and not-supported answers, busy and silent EC.
- The EC raises completion from a `_Qxx` method nothing runs yet, so the kext polls every 2 s. That also means no hotplug event
  is seen until the next poll.
- The ports' USB data side is the xHCI controllers already enumerating (1022:151e / 151f / 151a / 151b). USB4 routers (151c, 151d, class 0c0340) have no driver. DisplayPort over USB-C needs the GPU (880M) and is blocked on the GPU thread.

## Sound
- Linux treats UM5606 as ALC285 + four CS35L56 (quirk `ALC285_FIXUP_CS35L56_I2C_4`). Amps need tuning from
  `cirrus/cs35l56-b0-dsp1-misc-10431df3-amp{1..4}.bin` (no .wmfw; they tune the ROM firmware). Fetched and checked: each is 8.2 KB, 37 blocks, 24 algorithms, all consistent with the walker.
- `cs35l56_tuning.h` walks the "WMDR" file with every length checked, and plans the register writes; `cs35l56_amp.h` is the bring-up
  order (reset, id and revision B0 check, restricted-mode check, wait for boot, prevent hibernate, tuning, optional reinit, AUDIO_PLAY).
- **Not done:** reading the ROM firmware's algorithm list from the chip (needed to place blocks; the tests use a made-up table), the I2C bus access to I2CB
  from a kext (AnathemaI2CHID has a DesignWare master for I2CA; I2CB is the same controller type but a different instance), the reset GPIO through AnathemaAMDGPIO, and the HDA codec routing so the ALC285 sends to the amps over I2S.
  Wrong tuning can damage speakers (Cirrus warns the protection algorithm must match the speaker). Do not run on hardware without review of the final write list.
- Existing `AnathemaHDA` work (`agent/zenbook-hda-routing`) assumes an ALC294 codec. Linux's quirk for this subsystem id says ALC285. Neither is confirmed from this machine's logs: a codec dump (`AnathemaHDA:` log lines) settles it.

## Webcam
Boot logs show Apple's `AppleUSBHostCompositeDevice` selecting configuration 1 on the webcam, and the IR camera, HID and DFU nodes publishing. No UVC class driver lines appear in these logs,
so whether macOS's own camera stack binds is untested. Next step is a hardware look (`ioreg` for `AppleUSBVideoSupport`/UVC, then Photo Booth); no kext is needed unless that fails. Camera privacy shutter is an EC/HID matter, not covered.

## Tests
```
cd tools/m27/kext
g++ -std=gnu++17 -fsanitize=address,undefined AnathemaBT/test_btmtk.cpp -o /tmp/t1 && /tmp/t1
g++ -std=gnu++17 -fsanitize=address,undefined AnathemaBT/test_btmtk_usb.cpp -o /tmp/t2 && /tmp/t2 [BT_RAM_CODE_MT7925_1_1_hdr.bin]
g++ -std=gnu++17 -fsanitize=address,undefined AnathemaUCSI/test_ucsi.cpp -o /tmp/t3 && /tmp/t3
g++ -std=gnu++17 -fsanitize=address,undefined AnathemaHDA/cs35l56/test_cs35l56_tuning.cpp -o /tmp/t4 && /tmp/t4 [amp1.bin ...]
g++ -std=gnu++17 -fsanitize=address,undefined AnathemaHDA/cs35l56/test_cs35l56_amp.cpp -o /tmp/t5 && /tmp/t5 [amp1.bin]
```
The kext `.cpp` files (`AnathemaBT.cpp`, `AnathemaUCSI.cpp`) need the macOS SDK and were **not compiled** here (Linux container).

## What the all-drivers stick log shows (26C62, 8 cores, first boot, no BT/UCSI/HDA kexts in that stick)
- Bluetooth: USB 13d3:3608 enumerates at 22.38 s, USB 2, 480 Mbps, configuration 1 (Apple composite device). So the USB side of the MT7925 module is powered while the PCIe Wi-Fi function is not.
- Wi-Fi: the registry shows 14c3:7925, subsystem 1a3b:6370, class 0280. `AnathemaWiFi` then reports vendor ffff 240 ms later, which reads as the function dropping off the bus (D3 or link down), not a different card. Inference, not proven; the BT function is on a separate USB link and did enumerate, but both sit on one module, so a firmware power cut to the module (ACPI WLAN `_PS3`) would take BT with it. Test `anbt=1` on a boot where the Wi-Fi probe reads ffff.
- Webcam: ASUS FHD webcam (3277:0059), ASUS IR camera, Camera HID and Camera DFU all publish; the HID part binds `IOHIDEventDriver`. No UVC line either way, so the camera app test is still the check.
- Sound: three HDA-class functions on bus 196: 1002:1640 (HDMI audio, 196:0:1), 1022:15e3 (HD audio, 196:0:6) and 1022:15e2 (ACP, class 0480, 196:0:5), all with command register 0 (not enabled) and no driver bound. `AnathemaHDA` was not in that stick. `AnathemaI2CHID` found `SPKR` on I2CB at 0x30 and logged "no HID descriptor register": it reads only the first I2C address of the node, and the other three (0x31-0x33) plus 0x3A are not looked at. That confirms I2CB enumerates and its ACPI resources evaluate.
- Build: `AnathemaBT` and `AnathemaUCSI` build with `portable/build.sh` (clang 22, SDK 27.3 headers, `anathema-kextld`), 480600 and 35032 bytes. Both stay inert without `anbt=` / `anucsi=`. Stick recipe options for them live in the laptop stick recipe, which is not part of this change.
