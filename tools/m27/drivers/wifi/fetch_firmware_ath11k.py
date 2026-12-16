#!/usr/bin/env python3
"""Download Qualcomm's Wi-Fi firmware (WCN6855, QCA6390) from linux-firmware (pinned release, checked hashes).

The blobs are Qualcomm's, redistributable in unmodified binary form with their licence and notices
(LICENSE.QualcommAtheros_ath10k, which linux-firmware's WHENCE names for ath11k, and the Notice.txt beside each),
so they are fetched at install time and never committed.

usage: fetch_firmware_ath11k.py OUTDIR [wcn6855] [qca6390]      (default: both)
"""
import hashlib
import os
import sys
import urllib.request

BASE = "https://gitlab.com/kernel-firmware/linux-firmware/-/raw/20261124/"
LICENCE = {
    "LICENSES/LICENSE.QualcommAtheros_ath10k": "337a55102138d7baa143ee4a4c6c91693e0113fece35d380b2a12109e8c23b3f",
}
# hw2.1 of the WCN6855 uses the same files (links in linux-firmware)
CHIPS = {
    "wcn6855": {
        "ath11k/WCN6855/hw2.0/amss.bin": "e12b23ddc4b8d2d2a10a651a5d6fdcd00f60fcae884d2cf5dad17627211fcdfd",
        "ath11k/WCN6855/hw2.0/m3.bin": "0c590881870d0e6e98fc7d393ce05690e09287933b1b535e935bf5d98b77713f",
        "ath11k/WCN6855/hw2.0/board-2.bin": "3a92de58509ee13d417241a6b17be446fa3b0fa938c4cbd8492b1be25ae0f4a7",
        "ath11k/WCN6855/hw2.0/regdb.bin": "e1b774b1feda4cab01f5a26089124059539fc31544ac34129dce45c8ff26d645",
        "ath11k/WCN6855/hw2.0/Notice.txt": "770720d03de70ff503c6d9bb6f6932fc7833d078647fe8352c6d5d49d44bbc5f",
    },
    "qca6390": {
        "ath11k/QCA6390/hw2.0/amss.bin": "8ab2a06422e3989012df423bb6a156fde2c3feb4cd5db4c5d3588f674dc872ff",
        "ath11k/QCA6390/hw2.0/m3.bin": "1921d25edb52f90a7a0acc7275861e14399f904d579aae9f7ab1c4d28533fad6",
        "ath11k/QCA6390/hw2.0/board-2.bin": "4aa9f0fe15e9e2b6f9bb13b7187ed8ce035d9d46fb65fac5d5eba2c4e7edc091",
        "ath11k/QCA6390/hw2.0/Notice.txt": "2facd28901420b9b58248ec3c17d4ea4693165b72f36106d5537ea4bb9380f1b",
    },
}


def sha256(data):
    return hashlib.sha256(data).hexdigest()


def main():
    if len(sys.argv) < 2 or any(c not in CHIPS for c in sys.argv[2:]):
        sys.exit(__doc__)
    out = sys.argv[1]
    files = dict(LICENCE)
    for chip in sys.argv[2:] or CHIPS:
        files.update(CHIPS[chip])
    for src, want in files.items():
        name = src.split("/", 1)[1]
        path = os.path.join(out, name)
        if os.path.exists(path):
            with open(path, "rb") as f:
                if sha256(f.read()) == want:
                    print("ok      ", name)
                    continue
        with urllib.request.urlopen(BASE + src, timeout=300) as r:
            data = r.read()
        if sha256(data) != want:
            sys.exit(f"{name}: hash mismatch, not saved")
        os.makedirs(os.path.dirname(path) or ".", exist_ok=True)
        with open(path + ".part", "wb") as f:
            f.write(data)
        os.replace(path + ".part", path)
        print("fetched ", name)


if __name__ == "__main__":
    main()
