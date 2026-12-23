#!/usr/bin/env python3
"""Ten minutes with nothing running: CPU time used per process, and new crash reports.  idle.py [seconds]"""
import json, sys, time
import vm

REPORTS = "ls /Library/Logs/DiagnosticReports /Users/*/Library/Logs/DiagnosticReports 2>/dev/null | grep -E 'ips|diag|panic'"


def cpu_times():
    out = {}
    for line in vm.sh("ps -Ao pid=,time=,comm=").splitlines():
        p = line.split(None, 2)
        if len(p) == 3 and p[0].isdigit():
            m, s = p[1].rsplit(":", 1)
            secs = 0.0
            for part in m.split(":"):
                secs = secs * 60 + int(part)
            out[p[0]] = (secs * 60 + float(s), p[2])
    return out


secs = int(sys.argv[1]) if len(sys.argv) > 1 else 600
vm.shot("idle-start")
a, ra = cpu_times(), set(vm.sh(REPORTS).split())
time.sleep(secs)
b, rb = cpu_times(), set(vm.sh(REPORTS).split())
vm.shot("idle-end")
rows = sorted(((t - a.get(p, (0, ""))[0], name, p not in a) for p, (t, name) in b.items()), reverse=True)
res = {"seconds": secs, "uptime": vm.sh("uptime").strip(),
       "top": [{"cpu_s": round(d, 1), "percent": round(100 * d / secs, 1), "new_pid": new, "proc": n} for d, n, new in rows[:30]],
       "new_pids": sorted(n for p, (t, n) in b.items() if p not in a), "gone": sorted(n for p, (t, n) in a.items() if p not in b),
       "new_reports": sorted(rb - ra)}
(vm.W / "idle.json").write_text(json.dumps(res, indent=1))
print(json.dumps(res, indent=1))
