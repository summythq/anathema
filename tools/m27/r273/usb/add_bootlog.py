"""Append a diagnostic partition to make_stick's disposable output image only."""
import json
import os
import stat
import subprocess
import sys

TYPE = "6E766C6F-672D-616E-6174-68656D613031"
MIB = 1 << 20


def partitions(path):
    table = json.loads(subprocess.check_output(["sfdisk", "--json", path]))["partitiontable"]
    if table["label"] != "gpt" or table["sectorsize"] != 512:
        raise ValueError("expected a 512-byte-sector GPT image")
    return table["partitions"]


def append(path):
    path = os.path.abspath(path)
    if not stat.S_ISREG(os.lstat(path).st_mode):
        raise ValueError("expected a new regular image file")
    before = partitions(path)
    if any(p["type"].upper() == TYPE for p in before):
        raise ValueError("diagnostic partition already exists")
    # Do not reuse gaps. Keep every original partition at its exact location.
    offset = (os.path.getsize(path) + MIB - 1) // MIB * MIB
    start = offset // 512
    sectors = 64 * MIB // 512
    os.truncate(path, offset + 65 * MIB)
    subprocess.run(["sgdisk", "-e", path], check=True)
    subprocess.run(["sgdisk", "-n", f"0:{start}:{start + sectors - 1}",
                    "-t", "0:" + TYPE, "-c", "0:ANATHEMA-LOG", path], check=True)
    after = partitions(path)
    logs = [p for p in after if p["type"].upper() == TYPE]
    if len(logs) != 1 or len(after) != len(before) + 1 or not all(p in after for p in before):
        raise ValueError("unexpected partition table change")
    if (logs[0]["start"], logs[0]["size"]) != (start, sectors):
        raise ValueError("unexpected diagnostic partition bounds")
    with open(path, "r+b") as image:
        for base in (offset, offset + 32 * MIB):
            image.seek(base)
            image.write(b"ANATHEMA-BOOTLOG-V1".ljust(4096, b"\0"))
        image.flush()
        os.fsync(image.fileno())


if __name__ == "__main__":
    append(sys.argv[1])
