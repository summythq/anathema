#!/usr/bin/env python3
"""Read every crash report in the guest, save scrubbed copies to crashes/, group by signature into causes.json."""
import json
import sweep, vm

groups = {}
for p in sorted(sweep.reports()):
    d = sweep.digest(p)
    fr = d.get("frames") or []
    useful = [f for f in (d.get("last_exception") or fr) if not f.startswith(("libsystem_", "libc++", "libobjc", "dyld`", "CoreFoundation`__exception"))]
    sig = f'{d.get("exception")} {d.get("signal")} | ' + " < ".join(useful[:3])
    g = groups.setdefault(sig, {"count": 0, "procs": {}, "example": d["file"], "asi": d.get("asi"), "frames": fr, "last_exception": d.get("last_exception"), "termination": d.get("termination")})
    g["count"] += 1
    g["procs"][d.get("proc")] = g["procs"].get(d.get("proc"), 0) + 1
(vm.W / "causes.json").write_text(json.dumps(groups, indent=1))
for s, g in sorted(groups.items(), key=lambda x: -x[1]["count"]):
    print(g["count"], s[:200], "|", ", ".join(f"{k} x{v}" for k, v in g["procs"].items()))
