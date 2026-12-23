# Zenbook S16: firmware, I/O kexts and their boot arguments

For the ASUS Zenbook S16 (UM5606WA). Everything here is off unless its boot argument is set.

## Firmware

    python3 -I tools/m27/zenbook-s16/fetch_firmware.py OUT

downloads the AMD, Cirrus and MediaTek files from linux-firmware at the commits in `firmware.sha256`, checks each SHA-256 and
writes nothing if one differs. The commit is `c46910a4cbd8332ac45205424c5383dfbcb99ac5` (tag 20261124), except for the Bluetooth
file, which is in `69bc1ab24120d05e10f9a223f7ef49a517d0cbf1`.
Name one or more of `amdgpu`, `cirrus`, `bluetooth`, `wifi` to get only those. `--check OUT` checks without network.

| Files | Option |
|---|---|
| `OUT/amdgpu/` | `FIRMWARE=OUT RADEON_CHIPS=strix` for `AnathemaRadeon/build.py` |
| `OUT/cirrus/` | `M27_AMP_FW_DIR=OUT/cirrus` |
| `OUT/mediatek/mt7925/` | `M27_MT7925_BT_FW=OUT/mediatek/mt7925/BT_RAM_CODE_MT7925_1_1_hdr.bin` |
| `OUT/mediatek/mt76/` | `MT76_FW_DIR=OUT/mediatek/mt76` |

For a stick, `M27_ZENBOOK_FW=1` (with `M27_LAPTOP=1`) makes step 70 fetch the amp and Bluetooth files and set the two
`M27_` options, unless they are set already. The default is unchanged: no firmware is fetched.

`build-io.sh` builds the kexts below with the firmware inside.

## Boot arguments

| Argument | Used in the test image | What it does |
|---|---|---|
| `anbt=2` | yes | loads the Bluetooth firmware; `anbt=1` only reads the chip |
| `anbtspoof=1` | yes | shows bluetoothd a USB id from its own list |
| `anhcicheck=1` | yes | reads the HCI version once |
| `anucsi=1` | yes | USB-C port status, read only |
| `anamp=3` | yes | speaker amps: firmware, tuning and sound. `2` stays silent, `1` only tunes |
| `anampvol=40..30` | was `6`, now refused | start volume in dB below full scale; -30 dB is the ceiling |
| `anacp=1`, `2` | no | AMD microphone block; the laptop's microphone is on the codec, leave it off |

Bluetooth does not work yet: the firmware loads and bluetoothd dies soon after.
