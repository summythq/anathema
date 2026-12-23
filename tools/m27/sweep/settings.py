#!/usr/bin/env python3
"""Open every System Settings pane by its URL and photograph it.  settings.py [--redo] [ID ...]  ->  settings.jsonl"""
import json, sys, time
import sweep, vm

LIST = ('for a in /System/Library/ExtensionKit/Extensions/*.appex; do '
        'if grep -qa com.apple.Settings.extension.ui "$a/Contents/Info.plist"; then '
        'echo "$(defaults read "$a/Contents/Info" CFBundleIdentifier)|$a"; fi; done')


def run(pid_, path):
    name = path.rsplit("/", 1)[1][:-6]
    before = sweep.reports()
    vm.sh(f"open x-apple.systempreferences:{pid_}", user=vm.USER)
    time.sleep(20)
    host = vm.sh("pgrep -x 'System Settings'").split()
    ext = vm.sh(f"pgrep -f {vm.quote(path + '/Contents/MacOS/')}").split()
    wins = [w[2:5] for w in sweep.windows() if str(w[0]) in host and w[3] > 100]
    vm.shot("set-" + name)
    r = {"pane": name, "id": pid_, "host": len(host), "extension": len(ext), "windows": wins, "shot": f"set-{name}.png",
         "reports": [sweep.digest(p) for p in sorted(sweep.reports() - before)]}
    with open(vm.W / "settings.jsonl", "a") as f:
        f.write(json.dumps(r) + "\n")
    print(name, "| host", len(host), "| ext", len(ext), "| reports", [d.get("proc") for d in r["reports"]], flush=True)


if __name__ == "__main__":
    args = [a for a in sys.argv[1:] if a != "--redo"]
    panes = dict(l.split("|", 1) for l in vm.sh(LIST).splitlines() if "|" in l)
    done = set()
    if (vm.W / "settings.jsonl").exists() and "--redo" not in sys.argv:
        done = {json.loads(l)["id"] for l in open(vm.W / "settings.jsonl")}
    vm.sh("pkill -x 'System Settings'; true")
    for i in args or [i for i in panes if i not in done]:
        try:
            run(i, panes[i])
        except Exception as e:
            print(i, "SWEEP ERROR", repr(e), flush=True)
