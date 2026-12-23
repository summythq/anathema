#!/usr/bin/env python3
"""Download the firmware the ASUS Zenbook S16 (UM5606WA) kexts embed, from linux-firmware at pinned commits.

firmware.sha256, next to this script, has the commit and SHA-256 of every file. If one does not match, nothing is written.
The files are AMD's, Cirrus Logic's and MediaTek's, redistributable under the licences written to OUT/licenses. They are
fetched at build time and never committed; the licences have to go with anything that contains them.

usage: fetch_firmware.py OUT [amdgpu] [cirrus] [bluetooth] [wifi]     (default: all four)
       fetch_firmware.py --check OUT [set ...]                        (no network: check what is there)
then:  FIRMWARE=OUT RADEON_CHIPS=strix                                AnathemaRadeon/build.py
       M27_AMP_FW_DIR=OUT/cirrus                                      AnathemaI2CHID
       M27_MT7925_BT_FW=OUT/mediatek/mt7925/BT_RAM_CODE_MT7925_1_1_hdr.bin    AnathemaBT
       MT76_FW_DIR=OUT/mediatek/mt76                                  AnathemaWiFi, AnxWiFi80211
"""
import hashlib
import os
import sys
import urllib.error
import urllib.request

BASE = "https://gitlab.com/kernel-firmware/linux-firmware/-/raw/"
MANIFEST = os.path.join(os.path.dirname(os.path.abspath(__file__)), "firmware.sha256")
SETS = ("amdgpu", "cirrus", "bluetooth", "wifi")


def manifest(path=MANIFEST):
    """[(set, sha256, path under OUT, "commit/path" in linux-firmware)]"""
    rows = []
    with open(path, encoding="ascii") as f:
        for line in f:
            if line.strip() and not line.startswith("#"):
                kind, digest, local, commit, remote = line.split()
                if kind not in SETS or len(digest) != 64 or len(commit) != 40 or local.startswith("/") or ".." in local.split("/"):
                    sys.exit(f"bad manifest line: {line.strip()}")
                rows.append((kind, digest, local, f"{commit}/{remote}"))
    return rows


def good(path, digest):
    try:
        with open(path, "rb") as f:
            return hashlib.sha256(f.read()).hexdigest() == digest
    except FileNotFoundError:
        return False


def download(remote):
    try:
        with urllib.request.urlopen(BASE + remote, timeout=120) as r:
            return r.read()
    except urllib.error.HTTPError as e:
        # GitLab stops answering an address for an hour after some hundred files
        hint = f"; try again in {e.headers.get('Retry-After', '?')} s" if e.code == 429 else ""
        sys.exit(f"{remote}: {e}{hint}; nothing written")


def fetch(out, sets, get=download, rows=None):
    new = {}
    for kind, digest, local, remote in rows if rows is not None else manifest():
        if kind not in sets or local in new or good(os.path.join(out, local), digest):
            continue
        data = get(remote)
        got = hashlib.sha256(data).hexdigest()
        if got != digest:
            sys.exit(f"{remote}: sha256 {got}, expected {digest}; nothing written")
        new[local] = data
    for local, data in new.items():
        path = os.path.join(out, local)
        os.makedirs(os.path.dirname(path), exist_ok=True)
        with open(path + ".part", "wb") as f:
            f.write(data)
        os.replace(path + ".part", path)
    return len(new)


def check(out, sets, rows=None):
    """the files that are missing or different"""
    return [local for kind, digest, local, _ in (rows if rows is not None else manifest())
            if kind in sets and not good(os.path.join(out, local), digest)]


def main(argv):
    only_check = argv[:1] == ["--check"]
    args = argv[1:] if only_check else argv
    if not args or args[0].startswith("-") or any(a not in SETS for a in args[1:]):
        sys.exit(__doc__)
    out, sets = args[0], args[1:] or SETS
    n = 0 if only_check else fetch(out, sets)
    bad = check(out, sets)
    if bad:
        sys.exit("missing or different: " + ", ".join(bad))
    print(f"zenbook firmware ok in {out} ({', '.join(sets)}; {n} downloaded): do not commit")


if __name__ == "__main__":
    main(sys.argv[1:])
