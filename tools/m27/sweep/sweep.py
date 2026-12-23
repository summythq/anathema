#!/usr/bin/env python3
"""Open every app, wait, photograph, look for crashes and hangs, quit.  sweep.py [--redo] [NAME ...]

One JSON line per app goes to apps.jsonl; new crash reports go to crashes/ with identifiers removed.
"""
import json, sys, time, re
import vm

MAIN = ["Finder", "Safari", "TextEdit", "Notes", "Calendar", "Reminders", "Photos", "Preview", "Mail", "Messages", "Music", "Maps",
        "Weather", "Calculator", "Terminal", "System Settings", "App Store", "Activity Monitor", "Disk Utility", "Shortcuts"]
REPORTS = "ls /Library/Logs/DiagnosticReports/*.ips /Users/*/Library/Logs/DiagnosticReports/*.ips /Library/Logs/DiagnosticReports/*.panic 2>/dev/null"
PRIVATE = ("crashReporterKey", "userID", "deviceIdentifierForVendor", "sleepWakeUUID", "bootSessionUUID", "incident", "incident_id", "systemID", "sharedCache_uuid", "trialInfo")
WINDOWS_JS = ('ObjC.import("CoreGraphics");var l=ObjC.deepUnwrap(ObjC.castRefToObject($.CGWindowListCopyWindowInfo(1,0)));'
              'JSON.stringify(l.map(function(w){var b=w.kCGWindowBounds;return [w.kCGWindowOwnerPID,w.kCGWindowOwnerName,w.kCGWindowLayer,b.Width,b.Height,b.X,b.Y]}))')


def reports():
    return {p for p in vm.sh(REPORTS).splitlines() if p.startswith("/")}


def windows():
    out = vm.sh(f"osascript -l JavaScript -e {vm.quote(WINDOWS_JS)}", user=vm.USER)
    try:
        return json.JSONDecoder().raw_decode(out[out.index("["):])[0]
    except ValueError:
        return []


def digest(path):
    """Read one report, save a copy without identifiers, return what tells causes apart."""
    raw = vm.sh(f"cat {vm.quote(path)}")
    name = path.rsplit("/", 1)[1]
    (vm.W / "crashes").mkdir(exist_ok=True)
    try:
        head, body = raw.split("\n", 1)
        head, body = json.loads(head), json.loads(body)
    except ValueError:
        (vm.W / "crashes" / name).write_text(raw[:200000])
        return {"file": name}
    for d in (head, body):
        for k in PRIVATE:
            d.pop(k, None)
    (vm.W / "crashes" / name).write_text(json.dumps(head) + "\n" + json.dumps(body, indent=1))
    images = body.get("usedImages", [])
    threads = body.get("threads", [])
    ft = body.get("faultingThread", 0)

    def frames(fr):
        return [f'{images[f["imageIndex"]].get("name", "?") if f.get("imageIndex", -1) < len(images) else "?"}`{f.get("symbol") or hex(f.get("imageOffset", 0))}' for f in fr[:14]]

    return {"file": name, "proc": body.get("procName") or head.get("app_name"), "bug_type": head.get("bug_type"),
            "exception": body.get("exception", {}).get("type"), "signal": body.get("exception", {}).get("signal"),
            "termination": body.get("termination"), "asi": body.get("asi"),
            "last_exception": frames(body.get("lastExceptionBacktrace", [])),
            "frames": frames(threads[ft]["frames"]) if ft < len(threads) else []}


def main_thread(pid):
    out = vm.sh(f"sample {pid} 1 -mayDie 2>&1 | awk '/Call graph:/{{g=1}} g' | awk 'NR>2 && /^    [0-9]+ Thread_/{{exit}} {{print}}'", 180)
    lines = [l for l in out.splitlines() if l.strip()]
    deepest = [re.sub(r"^[ +!:|]*\d+ ", "", l)[:120] for l in lines[-6:]]
    return ("idle" if re.search(r"mach_msg2?_trap", out) and "CFRunLoop" in out else "busy-or-blocked"), deepest


def run(path):
    name = path.rsplit("/", 1)[1][:-4]
    slug = re.sub(r"\W+", "-", name.lower()).strip("-")
    exe = vm.sh(f"defaults read {vm.quote(path + '/Contents/Info')} CFBundleExecutable").strip()
    if vm.ensure_session():
        print(name, ": the session had ended, logged in again", flush=True)
    ws = vm.sh("pgrep -x WindowServer").strip()
    vm.sh("pkill -x UserNotificationCenter; pkill -x 'Problem Reporter'; true")  # a crash box from the app before would cover this one
    before = reports()
    t0 = time.monotonic()
    out = vm.sh(f"open {vm.quote(path)} 2>&1", user=vm.USER).strip()
    pids, win, first = [], [], None
    # pgrep -x cannot see names longer than 16 characters, so match the path inside the bundle
    find = f"pgrep -f {vm.quote(path + '/Contents/MacOS/')}" if name != "Safari" else "pgrep -x Safari"
    while time.monotonic() - t0 < 60:
        time.sleep(5)
        pids = vm.sh(find).split()
        win = [w for w in windows() if str(w[0]) in pids and w[2] < 20 and w[3] > 100 and w[4] > 80]
        if win:
            first = int(time.monotonic() - t0)
            break
    time.sleep(20)
    pids = vm.sh(find).split()
    all_ = windows()
    win = [w for w in all_ if str(w[0]) in pids and w[2] < 25 and w[3] > 100 and w[4] > 80]
    vm.shot("app-" + slug)
    state, deep = main_thread(pids[0]) if pids else ("gone", [])
    rss = vm.sh(f"ps -o rss=,%cpu=,state= -p {pids[0]}").strip() if pids else ""
    new = sorted(reports() - before)
    logs = vm.sh(f"log show --last 100s --style compact --predicate 'process == \"{exe}\" AND (messageType == error OR messageType == fault)' 2>/dev/null | cut -c1-260 | head -60", 150)
    # quit as a person would
    vm.combo("meta_l+q"); time.sleep(8)
    quit_ = "ok"
    if name != "Finder" and vm.sh(find).split():
        vm.shot("app-" + slug + "-noquit")
        quit_ = "did not quit with cmd+q"
        vm.combo("esc"); time.sleep(2); vm.combo("meta_l+q"); time.sleep(6)
        if vm.sh(find).split():
            vm.sh("kill -9 " + " ".join(vm.sh(find).split()))
        else:
            quit_ = "quit on second try"
    new = sorted(set(new) | (reports() - before))
    others = sorted({w[1] for w in all_ if str(w[0]) not in pids and w[2] < 20 and w[3] > 200 and w[1] not in ("Finder", "Dock", "Window Server", "WindowManager", "Notification Center")})
    r = {"windowserver_died": vm.sh("pgrep -x WindowServer").strip() != ws, "app": name, "path": path, "open": out, "pids": len(pids), "first_window_s": first, "windows": [w[2:5] for w in win], "main_thread": state,
         "deepest": deep, "ps": rss, "quit": quit_, "other_windows": others, "shot": f"app-{slug}.png", "reports": [digest(p) for p in new],
         "log_errors": logs.splitlines()}
    with open(vm.W / "apps.jsonl", "a") as f:
        f.write(json.dumps(r) + "\n")
    print(name, "| pids", len(pids), "| window", first, "| wins", len(win), "|", state, "| quit", quit_, "| reports", [d.get("proc") for d in r["reports"]], "| others", others, flush=True)


if __name__ == "__main__":
    args = [a for a in sys.argv[1:] if a != "--redo"]
    paths = [p for p in vm.sh("ls -d /System/Applications/*.app /System/Applications/Utilities/*.app /Applications/*.app /Applications/Utilities/*.app "
                              "/System/Library/CoreServices/Finder.app /System/Volumes/Preboot/Cryptexes/App/System/Applications/Safari.app 2>/dev/null").splitlines() if p.endswith(".app")]
    by = {}
    for p in paths:
        by.setdefault(p.rsplit("/", 1)[1][:-4], p)
    order = [n for n in MAIN if n in by] + sorted(n for n in by if n not in MAIN)
    done = set()
    if (vm.W / "apps.jsonl").exists() and "--redo" not in sys.argv:
        done = {json.loads(l)["app"] for l in open(vm.W / "apps.jsonl")}
    for n in (args or [n for n in order if n not in done]):
        try:
            run(by[n])
        except Exception as e:  # keep going; the gap shows in apps.jsonl
            print(n, "SWEEP ERROR", repr(e), flush=True)
