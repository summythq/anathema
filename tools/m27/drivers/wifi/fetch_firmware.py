#!/usr/bin/env python3
"""Download Intel's Wi-Fi firmware from linux-firmware (pinned release, checked hashes).

The blobs are Intel's, redistributable in unmodified binary form with their licence
(LICENCE.iwlwifi_firmware), so they are fetched at install time and never committed.

usage: fetch_firmware.py OUTDIR
"""
import hashlib
import os
import sys
import urllib.request

BASE = "https://gitlab.com/kernel-firmware/linux-firmware/-/raw/20261124/"
FILES = {
    "LICENSES/LICENCE.iwlwifi_firmware": "LICENCE",
    "intel/iwlwifi/iwlwifi-cc-a0-77.ucode": "AX200",
}
HASHES = {
    "LICENCE.iwlwifi_firmware": "16d5040c7cf851fc693b7542e20870935b99802533ea1bfd231c377a2305e5c5",
    "iwlwifi-cc-a0-77.ucode": "19db22bb74427b2be3490ea3dcd19f1a4f1821233c9bfdec822be5a10cf8d335",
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
