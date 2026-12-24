#!/usr/bin/env python3
# SPDX-License-Identifier: MIT
# gen.py OUTDIR [NAME...]: writes the test cases of cases.py as OUTDIR/NAME/{case.mf,*.bin} and copies their MSL.
import os, shutil, sys
import numpy as np
here = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, here)
from cases import CASES

out = sys.argv[1]
only = set(sys.argv[2:])
for c in CASES:
    if only and c["name"] not in only:
        continue
    d = os.path.join(out, c["name"])
    os.makedirs(d, exist_ok=True)
    shutil.copy(os.path.join(here, "..", "fixtures", "msl", c["msl"]), d)
    lines = [f"kernel {c['kernel']}", f"msl {c['msl']}", "%s %d %d %d" % c["dispatch"], "tg %d %d %d" % c["tg"]]
    for p in c["ptrs"]:
        lines.append("ptr %d %d %d %d" % p)
    for slot, n in sorted(c["tgmem"].items()):
        lines.append(f"tgmem {slot} {n}")
    for bf in c["buffers"]:
        kind, slot = bf[0], bf[1]
        if kind == "in":
            bf[2].tofile(os.path.join(d, f"in{slot}.bin"))
            lines.append(f"buffer {slot} in in{slot}.bin")
        elif kind == "bytes":
            bf[2].tofile(os.path.join(d, f"bytes{slot}.bin"))
            lines.append(f"bytes {slot} bytes{slot}.bin")
        elif kind == "out":
            bf[2].tofile(os.path.join(d, f"want{slot}.bin"))
            size = bf[5] or bf[2].nbytes
            lines.append(f"buffer {slot} out {size} want{slot}.bin {bf[3]} {bf[4]!r}")
        else:
            bf[2].tofile(os.path.join(d, f"in{slot}.bin"))
            bf[3].tofile(os.path.join(d, f"want{slot}.bin"))
            lines.append(f"buffer {slot} inout in{slot}.bin want{slot}.bin {bf[4]} {bf[5]!r}")
    open(os.path.join(d, "case.mf"), "w").write("\n".join(lines) + "\n")
    print(c["name"])
