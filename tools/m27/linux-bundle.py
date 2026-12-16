#!/usr/bin/env python3
"""Pack the Linux beta bundle from a staged anathema-beta1/ folder, adding the third party notices.

usage: tools/m27/linux-bundle.py STAGE_DIR OUT.tar.gz

STAGE_DIR holds anathema-core, assets/ and BUILD-INFO.txt. LICENSES/THIRD_PARTY.txt is written from this
checkout (the notices that have to go with binary copies), so run it from the commit the binaries came from.
"""
import os
import sys
import tarfile

TOP = "anathema-beta1"
NOTICES = ("THIRD_PARTY.md", "tools/m27/kext/AnathemaACPIPlatform/acpica/LICENSE.BSD-3-Clause")


def main():
    if len(sys.argv) != 3:
        sys.exit(__doc__)
    stage, out = sys.argv[1], sys.argv[2]
    for need in ("anathema-core", "assets", "BUILD-INFO.txt"):
        if not os.path.exists(os.path.join(stage, need)):
            sys.exit(f"{stage}: missing {need}")
    repo = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "..")
    texts = []
    for rel in NOTICES:
        with open(os.path.join(repo, rel), "rb") as f:
            texts.append(f.read().replace(b"\r\n", b"\n"))
    os.makedirs(os.path.join(stage, "LICENSES"), exist_ok=True)
    with open(os.path.join(stage, "LICENSES", "THIRD_PARTY.txt"), "wb") as f:
        f.write(b"\n## ACPICA licence (AnathemaACPIPlatform.kext)\n\n".join(texts))

    def clean(info):
        info.uid = info.gid = 0
        info.uname = info.gname = ""
        return None if os.path.basename(info.name) in (".DS_Store",) else info

    with tarfile.open(out, "x:gz", format=tarfile.GNU_FORMAT) as tar:
        tar.add(stage, arcname=TOP, filter=clean)


if __name__ == "__main__":
    main()
