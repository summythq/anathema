#!/usr/bin/env python3
"""Download MediaTek's MT7921, MT7922 and MT7925 Wi-Fi firmware from linux-firmware (pinned release, checked hashes).

The blobs are MediaTek's, redistributable with their licence (LICENCE.mediatek), so they are fetched at build time
and never committed. The licence text has to go with anything that contains them.

usage: fetch_firmware_mt76.py OUTDIR
"""
import hashlib
import os
import sys
import urllib.request

BASE = "https://gitlab.com/kernel-firmware/linux-firmware/-/raw/20261124/"
FILES = {
    "LICENSES/LICENCE.mediatek": "licence",
    "mediatek/WIFI_MT7961_patch_mcu_1_2_hdr.bin": "MT7921 ROM patch",
    "mediatek/WIFI_RAM_CODE_MT7961_1.bin": "MT7921 firmware",
    "mediatek/WIFI_MT7922_patch_mcu_1_1_hdr.bin": "MT7922 ROM patch",
    "mediatek/WIFI_RAM_CODE_MT7922_1.bin": "MT7922 firmware",
    "mediatek/mt7925/WIFI_MT7925_PATCH_MCU_1_1_hdr.bin": "MT7925 ROM patch",
    "mediatek/mt7925/WIFI_RAM_CODE_MT7925_1_1.bin": "MT7925 firmware",
}
HASHES = {
    "LICENCE.mediatek": "a90d3f66704d85889945fec5525ea77622549da83aced1aac99828383f8f1805",
    "WIFI_MT7961_patch_mcu_1_2_hdr.bin": "a276c06c2b772adb50b86639d33c82824ff4c21d617feb78caea74c040b873f6",
    "WIFI_RAM_CODE_MT7961_1.bin": "b94217a951518a9c14095765f367bc5dd7698f2dc033941d6f18fc2ebd6a2ab9",
    "WIFI_MT7922_patch_mcu_1_1_hdr.bin": "5356256c3a361ce6a06165f67cb01b55aecaac0e2f8d2d9cbde6312c4cf1a91c",
    "WIFI_RAM_CODE_MT7922_1.bin": "ae4dab06cc1849682e254fe97183ed093c51382baca9b3f8a00fd6809ab71884",
    "WIFI_MT7925_PATCH_MCU_1_1_hdr.bin": "67ff85f1a39d1a100a51abd8e2a26edd2f198d7052514b6b8981948b231e5016",
    "WIFI_RAM_CODE_MT7925_1_1.bin": "329c0e27f780550789e4eba47452731b1723f69f9e67f525d0e50bf3cd2978ac",
}


def sha256(data):
    return hashlib.sha256(data).hexdigest()


def main():
    if len(sys.argv) != 2:
        sys.exit(__doc__)
    out = sys.argv[1]
    os.makedirs(out, exist_ok=True)
    for src in FILES:
        name = os.path.basename(src)
        path = os.path.join(out, name)
        if os.path.exists(path):
            with open(path, "rb") as f:
                if sha256(f.read()) == HASHES[name]:
                    print("ok      ", name)
                    continue
        with urllib.request.urlopen(BASE + src, timeout=120) as r:
            data = r.read()
        if sha256(data) != HASHES[name]:
            sys.exit(f"{name}: hash mismatch, not saved")
        with open(path + ".part", "wb") as f:
            f.write(data)
        os.replace(path + ".part", path)
        print("fetched ", name)


if __name__ == "__main__":
    main()
