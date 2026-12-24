#!/usr/bin/env python3
"""Download Intel's Wi-Fi firmware from linux-firmware (pinned release, checked hashes).

The blobs are Intel's, redistributable in unmodified binary form with their licence
(LICENCE.iwlwifi_firmware), so they are fetched at install time and never committed.

usage: fetch_firmware.py OUTDIR
"""
import hashlib
import os
import sys
import time
import urllib.error
import urllib.request

TAG = "20261124"
# the same tag in two places: GitLab limits how many files one address may take in a short time (HTTP 429)
BASES = [
    f"https://gitlab.com/kernel-firmware/linux-firmware/-/raw/{TAG}/%s",
    f"https://git.kernel.org/pub/scm/linux/kernel/git/firmware/linux-firmware.git/plain/%s?h={TAG}",
]
FILES = {
    "LICENSES/LICENCE.iwlwifi_firmware": "LICENCE",
    "intel/iwlwifi/iwlwifi-cc-a0-77.ucode": "AX200",
    # the integrated (CNVi) parts with the HR radio: AX201, AX101, AX203. The driver picks by MAC step
    "intel/iwlwifi/iwlwifi-Qu-b0-hr-b0-77.ucode": "AX201/AX101/AX203 on Qu B0 (Ice Lake)",
    "intel/iwlwifi/iwlwifi-Qu-c0-hr-b0-77.ucode": "AX201/AX101/AX203 on Qu C0",
    "intel/iwlwifi/iwlwifi-QuZ-a0-hr-b0-77.ucode": "AX201/AX101/AX203 on QuZ (Comet Lake, Tiger Lake)",
    "intel/iwlwifi/iwlwifi-Qu-b0-jf-b0-77.ucode": "9560/9462/9461 on Qu B0 (Ice Lake)",
    "intel/iwlwifi/iwlwifi-Qu-c0-jf-b0-77.ucode": "9560/9462/9461 on Qu C0",
    "intel/iwlwifi/iwlwifi-QuZ-a0-jf-b0-77.ucode": "9560/9462/9461 on QuZ (Comet Lake, Tiger Lake)",
    # the AX210 generation: the firmware, and for the GF radio the platform NVM (PNVM) that goes with it
    "intel/iwlwifi/iwlwifi-ty-a0-gf-a0-77.ucode": "AX210",
    "intel/iwlwifi/iwlwifi-ty-a0-gf-a0.pnvm": "AX210",
    "intel/iwlwifi/iwlwifi-so-a0-gf-a0-77.ucode": "AX211 (12th to 14th generation Core)",
    "intel/iwlwifi/iwlwifi-so-a0-gf-a0.pnvm": "AX211",
    "intel/iwlwifi/iwlwifi-so-a0-hr-b0-77.ucode": "AX201/AX203/AX101 on 12th generation and later platforms",
    "intel/iwlwifi/iwlwifi-ma-b0-gf-a0-89.ucode": "AX211 on Meteor Lake",
    "intel/iwlwifi/iwlwifi-ma-b0-gf-a0.pnvm": "AX211 on Meteor Lake",
    "intel/iwlwifi/iwlwifi-9260-th-b0-jf-b0-46.ucode": "9260",
    "intel/iwlwifi/iwlwifi-9000-pu-b0-jf-b0-46.ucode": "9560/9462/9461 (CNVi)",
    "intel/iwlwifi/iwlwifi-8265-36.ucode": "8265",
    "intel/iwlwifi/iwlwifi-8000C-36.ucode": "8260",
}
HASHES = {
    "LICENCE.iwlwifi_firmware": "16d5040c7cf851fc693b7542e20870935b99802533ea1bfd231c377a2305e5c5",
    "iwlwifi-cc-a0-77.ucode": "19db22bb74427b2be3490ea3dcd19f1a4f1821233c9bfdec822be5a10cf8d335",
    "iwlwifi-Qu-b0-hr-b0-77.ucode": "5e53c77a19f0cfabe039541bad814f90f47a6fec75ca6e3274610167c25897de",
    "iwlwifi-Qu-c0-hr-b0-77.ucode": "71bfd1f64299dcc32a6b3ff068a3b7c189f56a78d9d90add4b79cd463506700e",
    "iwlwifi-QuZ-a0-hr-b0-77.ucode": "8f1b9bb98739a402d8414b7855b2c42256550ede329d06947d0f431f538dde77",
    "iwlwifi-Qu-b0-jf-b0-77.ucode": "c7fb1927e212139f866caeea7994b6ca201c28f70164b37add9072a0ba1be131",
    "iwlwifi-Qu-c0-jf-b0-77.ucode": "e4a8cd2e56a522187ee151c1ced152a5e705fd9a138423ad202ff75ba4062b43",
    "iwlwifi-QuZ-a0-jf-b0-77.ucode": "6b9013d1c9987042ad6a62e28a8e142c8a1f0348d783176a290be549d8902262",
    "iwlwifi-ty-a0-gf-a0-77.ucode": "fd8977dbfacfe50b8a6601479aa9ffd21d01e274e4a9efd13935dd9d667fd45b",
    "iwlwifi-ty-a0-gf-a0.pnvm": "9ec7f36114c68d518f6c34212c3e7959ff60be0d1fae8e774a70cf6d9b7159fd",
    "iwlwifi-so-a0-gf-a0-77.ucode": "87590ea9535a8939fddb296bc7622f3a900f28f47b45cb4e435a2a1d5f496ccd",
    "iwlwifi-so-a0-gf-a0.pnvm": "1597d11ad821a8e0c313c8bcac6201522407b10f60c78740bc057fac7f148d62",
    "iwlwifi-so-a0-hr-b0-77.ucode": "bed4958236366c3c451b3ec994a56b2ad83c08d70e0a1eae42fb00f2eaabbcc8",
    "iwlwifi-ma-b0-gf-a0-89.ucode": "fd745741f4b9d722cfdc313747f04b4375c1e30370b97de59e2e9712e151822e",
    "iwlwifi-ma-b0-gf-a0.pnvm": "9d540dde17b8fce6bc08d39ac7745bafa724b6d49825c745aeb5650223424d98",
    "iwlwifi-9260-th-b0-jf-b0-46.ucode": "05f4c12514fddfd56fea660b3d2eb6b6e6f4a87a324d5d40464050312ddca911",
    "iwlwifi-9000-pu-b0-jf-b0-46.ucode": "9a0c5d938646942f9798e6212579c25771e4bb44301cd409b82abe361ca2c3e0",
    "iwlwifi-8265-36.ucode": "1336afcd028ed094d1fe33893c84c273bb5711be52970040344a75a12f276d56",
    "iwlwifi-8000C-36.ucode": "479931721f5e168d69d67c297c11738acd75da390adb94f96030a1055f4cf57a",
}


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
    for src in FILES:
        name = os.path.basename(src)
        path = os.path.join(out, name)
        if os.path.exists(path):
            with open(path, "rb") as f:
                if sha256(f.read()) == HASHES[name]:
                    print("ok      ", name)
                    continue
        data = get(src)
        if sha256(data) != HASHES[name]:
            sys.exit(f"{name}: hash mismatch, not saved")
        with open(path + ".part", "wb") as f:
            f.write(data)
        os.replace(path + ".part", path)
        print("fetched ", name)


if __name__ == "__main__":
    main()
