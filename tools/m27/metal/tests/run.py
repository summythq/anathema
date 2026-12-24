#!/usr/bin/env python3
# SPDX-License-Identifier: MIT
# run.py CASES AIRDIR AIR2SPV VKRUN DEVICE SUBGROUP [NAME...]: translates each case's kernel from its AIR fixture
# (AIRDIR/<msl base>.<kernel>.air, made by fixtures/regen.sh) with the device's subgroup size, validates it with
# spirv-val, runs it with vkrun on DEVICE and prints one line per case and a total.
import json, os, subprocess, sys

cases, airdir, air2spv, vkrun, device, sub = sys.argv[1:7]
only = set(sys.argv[7:])
tmp = os.path.join(cases, "_spv")
os.makedirs(tmp, exist_ok=True)
res = {"PASS": 0, "FAIL": 0, "UNSUPPORTED": 0, "INVALID": 0}
for name in sorted(os.listdir(cases)):
    mf = os.path.join(cases, name, "case.mf")
    if not os.path.exists(mf) or (only and name not in only):
        continue
    lines = dict(l.split(None, 1) for l in open(mf).read().splitlines() if l and l.split()[0] in ("kernel", "msl"))
    kernel, msl = lines["kernel"].strip(), lines["msl"].strip()
    air = os.path.join(airdir, "%s.%s.air" % (msl[:-6], kernel))
    spv, info = os.path.join(tmp, name + ".spv"), os.path.join(tmp, name + ".json")
    t = subprocess.run([air2spv, air, kernel, "-o", spv, "-i", info, "--subgroup", sub], capture_output=True, text=True)
    if t.returncode:
        res["UNSUPPORTED"] += 1
        print("UNSUPPORTED %-22s %s" % (name, t.stderr.strip().split(": ", 2)[-1][:150]))
        continue
    v = subprocess.run(["spirv-val", "--target-env", "vulkan1.3", spv], capture_output=True, text=True)
    if v.returncode:
        res["INVALID"] += 1
        print("INVALID     %-22s %s" % (name, v.stderr.strip()[:150]))
        continue
    ki = json.load(open(info))
    cmd = [vkrun, "-d", device, "-s", str(ki["static_tg"])]
    if ki.get("simd_emulated"):
        cmd += ["-S"]
    if ki["const_bytes"]:
        cmd += ["-c", info + ".const"]
    try:
        r = subprocess.run(cmd + [mf, spv], capture_output=True, text=True, timeout=120)
        ok = r.returncode == 0
        msg = (r.stdout + r.stderr).strip().splitlines()
    except subprocess.TimeoutExpired:
        ok, msg = False, ["timeout (hang?)"]
    res["PASS" if ok else "FAIL"] += 1
    print("%-11s %-22s %s" % ("PASS" if ok else "FAIL", name, "" if ok else " | ".join(msg[:3])[:200]))
print("total: %s" % ", ".join("%s %d" % kv for kv in res.items()))
