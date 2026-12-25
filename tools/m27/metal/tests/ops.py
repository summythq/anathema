#!/usr/bin/env python3
# SPDX-License-Identifier: MIT
# ops.py AIR2SPV VKRUN DEVICE: runs ops.ll on a Vulkan device, with 32 lanes to a subgroup and with emulated SIMD-groups,
# and compares with the results worked out here. Needs llvm-as and spirv-val.
import json, os, struct, subprocess, sys, tempfile

air2spv, vkrun, device = os.path.abspath(sys.argv[1]), os.path.abspath(sys.argv[2]), sys.argv[3]
here, M = os.path.dirname(os.path.abspath(__file__)), 0xffffffff
N = 64
x = [(0x9e3779b9 * (i + 1) & M) << (i % 32) & M for i in range(N + 1)]
x[3], x[4], x[5], x[9] = 0, 0, 999, 0x80000000


def signed(v): return v - (1 << 32) if v >> 31 else v
def ctz(v, w): return w if not v else (v & -v).bit_length() - 1
def f32(v): return struct.unpack("<I", struct.pack("<f", v))[0]


want = b""
for i in range(N):
    q, at, v, wide = i & ~3, i & 3, x[i], x[i] | x[i + 1] << 32
    y, k = -1412567040 & M, i % 32
    row = [10 * (i + 1 if at < 3 else i), 10 * (i - 1 if at else i), 10 * (q + (at + 1) % 4), 10 * (q + (at - 1) % 4),
           10 * (i & ~31) + 7, 32, i & 31, ctz(v & 0xffff, 16), ctz(wide, 64), max(v - 1000, 0),
           ((v << 32 | y) << k >> 32) & M, max(-1 << 31, min((1 << 31) - 1, signed(v) * 65536 - 3)) & M,
           (min(v, 10 * i, 100) + max(signed(v), 10 * i, 100)) & M]
    row += [f32((v >> 9 * c & 511) * 2.0 ** ((v >> 27) - 24)) for c in range(3)]
    row += [[11, 21, 12, 12][at] + (i >> 2 & 1), wide & M, wide >> 32, 0]
    fin = v & 0x7fdffbff
    row += [f32(struct.unpack("<e", struct.pack("<H", h))[0]) for h in ((fin & 0x7ff) << 4, (fin >> 11 & 0x7ff) << 4, (fin >> 22) << 5)]
    row += [v & 1023, v >> 10 & 1023, v >> 20 & 1023, v >> 30, i % 32 == 0, 16 - (v & 0xffff).bit_length(), 64 - (wide >> i).bit_length(),
            wide.bit_count() | i.bit_count() << 8]
    want += struct.pack("<31I", *row)

with tempfile.TemporaryDirectory() as t:
    p = lambda n: os.path.join(t, n)
    open(p("in"), "wb").write(struct.pack("<%dI" % len(x), *x))
    open(p("want"), "wb").write(want)
    open(p("case.mf"), "w").write("kernel ops\nmsl none\nthreads %d 1 1\ntg 32 1 1\nbuffer 0 in in\nbuffer 1 out %d want bytes 0\n" % (N, len(want)))
    subprocess.run(["llvm-as", os.path.join(here, "ops.ll"), "-o", p("ops.air")], check=True)
    for sub in "32", "8":
        subprocess.run([air2spv, p("ops.air"), "ops", "-o", p("ops.spv"), "-i", p("ops.json"), "--subgroup", sub], check=True)
        subprocess.run(["spirv-val", "--target-env", "vulkan1.3", p("ops.spv")], check=True)
        info = json.load(open(p("ops.json")))
        cmd = [vkrun, "-d", device, "-s", str(info["static_tg"]), "-c", "ops.json.const"] + ["-S"] * info["simd_emulated"]
        subprocess.run(cmd + ["case.mf", "ops.spv"], check=True, cwd=t)  # vkrun takes -c from its folder
print("ops: ok")
