#!/usr/bin/env python3
"""Download Realtek's rtw89 Wi-Fi firmware from linux-firmware (pinned commit, checked hashes).

The blobs are Realtek's, redistributable in unmodified binary form with their licence
(LICENCE.rtlwifi_firmware.txt), so they are fetched at install time and never committed.

usage: fetch_firmware_rtw89.py OUTDIR
"""
import hashlib
import os
import sys
import time
import urllib.error
import urllib.request

COMMIT = "d947e4e8e314e9254a1242dc1a5d9cede2cce33d"
BASES = [
    f"https://git.kernel.org/pub/scm/linux/kernel/git/firmware/linux-firmware.git/plain/%s?id={COMMIT}",
    f"https://gitlab.com/kernel-firmware/linux-firmware/-/raw/{COMMIT}/%s",
]
# files the bundled AirPort_RTW89 core driver embeds (all rtw89 chips it knows, not just this PC's RTL8852BTE)
HASHES = {
    "rtw8851b_fw-1.bin": "1c4ccb5fa06bf5649146025e95993db66876a1fbc0bd766ec05686587f69c1b7",
    "rtw8852a_fw-1.bin": "fdb5513cf7372440d7980a61aa4b753b192b056734a978458ae4a4ef7f4b2c1e",
    "rtw8852b_fw-2.bin": "6ff6aeb56bb5b85cba333b755f8cc1dbfe9ff6e5b16e39f6ba01ce7f1eaa7714",
    "rtw8852bt_fw.bin": "b75914312181a2cd8a15fe65024d218e875324de9231ce2071e31513bffbffa3",
    "rtw8852c_fw-2.bin": "916e87d1470bce5400712f53d419ae68a0f44d858670c57e118d4f0b1d89c5b4",
    "rtw8922a_fw-4.bin": "d11927f593c82879bd0437435475d7915a60932374747984b3dc906a23009dea",
    "rtw8922d_fw.bin": "95cbd1630267b6fa6e1736fc3fbc85d9339d0d52dfe71b5042ddb448196bfc5a",
    "rtw8922ds_fw.bin": "e2718524d6808c7c0cd4eea1a9597a9c99c5001ae7e29507bab2b4a4199c5d8f",
    "LICENCE.rtlwifi_firmware.txt": "a61351665b4f264f6c631364f85b907d8f8f41f8b369533ef4021765f9f3b62e",
}
SOURCES = {name: f"rtw89/{name}" for name in HASHES if name.endswith(".bin")}
SOURCES["LICENCE.rtlwifi_firmware.txt"] = "LICENSES/LICENCE.rtlwifi_firmware.txt"


def sha256(data):
    return hashlib.sha256(data).hexdigest()


def get(src):
    """the file's bytes, from the first place that gives them; a busy server is asked again, a little later"""
    err = None
    for attempt in range(3):
        for base in BASES:
            try:
                # git.kernel.org refuses Python's default client name
                req = urllib.request.Request(base % src, headers={"User-Agent": "anathema-fetch-firmware/1"})
                with urllib.request.urlopen(req, timeout=120) as r:
                    return r.read()
            except (urllib.error.URLError, TimeoutError) as e:
                err = e
        time.sleep(10 * (attempt + 1))
    sys.exit(f"{src}: {err}")


def main():
    if len(sys.argv) != 2:
        sys.exit(__doc__)
    out = sys.argv[1]
    os.makedirs(out, exist_ok=True)
    for name, want in HASHES.items():
        path = os.path.join(out, name)
        if os.path.exists(path):
            with open(path, "rb") as f:
                if sha256(f.read()) == want:
                    print("ok      ", name)
                    continue
        data = get(SOURCES[name])
        if sha256(data) != want:
            sys.exit(f"{name}: hash mismatch, not saved")
        with open(path + ".part", "wb") as f:
            f.write(data)
        os.replace(path + ".part", path)
        print("fetched ", name)
    # the same manifest the upstream driver's `make fetch-firmware` checks against
    with open(os.path.join(out, "SHA256SUMS"), "w") as f:
        for name, digest in HASHES.items():
            f.write(f"{digest}  {name}\n")


if __name__ == "__main__":
    main()
