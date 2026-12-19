#!/usr/bin/env python3
"""Classify app-test results and write the summary.

usage: classify.py LAB [--run run|run-guest]     every LAB/out/TOKEN -> LAB/out/TOKEN/result.json,
                                                 LAB/results.csv, LAB/results.md (table + top blockers)

Outcomes (first that applies):
  skip            nothing to test: no .app in the download, no Mach-O, x86_64 only
  invalid-x86     the x86 proof failed (verify.py): x86 code not written by m27aot is in the bundle; never launched
  translate-fail  m27aot failed on the main executable (exit 2 unsupported/encrypted, 3 failed, 4 resources)
  void            the guest panicked or rebooted during the run (the run says nothing about the app; rerun it)
  launch-fail     never seen running and no crash: open's error, dyld, code signing, ...
  crash           a crash report or an m27aot-crash line for the app's process
  one-shot        ran and exited with status 0 before the first probe (15 s), no crash (a helper such as cd to)
  exited          ran, then left without a crash
  hung            alive at 60 s, no window or status item, and spinning (cpu time ~ wall time)
  no-ui           alive at 60 s, no window or status item, idle (a background app, or stuck waiting)
  needs-tcc       stopped working because of a privacy permission: its own words say one is missing (or it left
                  after a denied request); blocked until #230 (the kernel's Quarantine stand-in left tccd without
                  the requester's audit token). Asking tccd alone is only a note (tcc_requests)
  runs            alive at 60 s with a window or a menu bar status item (a window after a second `open` counts)
  runs-menubar    alive, its status item exists but is not placed (known issue D6: no MenuBarAgent on these
                  images), no window: not a translation failure
A failure signature groups identical failures across apps; hex addresses and pids are normalised away.
"""
import csv, glob, json, os, re, sys
from collections import defaultdict

ABORT_FRAMES = {"__pthread_kill", "pthread_kill", "abort", "__abort", "abort_with_payload", "__abort_with_payload",
                "abort_with_reason", "_os_crash", "__cxa_throw", "objc_exception_throw", "std::terminate()",
                "_objc_terminate()", "__cxxabiv1::failed_throw(__cxxabiv1::__cxa_exception*)", "__assert_rtn",
                "__report_fatal_error", "_swift_runtime_on_report", "_os_crash_fmt", "__libc_abort"}
SYSTEM_LIBS = ("libsystem_kernel.dylib", "libsystem_pthread.dylib", "libsystem_c.dylib", "libc++abi.dylib",
               "libsystem_platform.dylib", "libdyld.dylib", "dyld")


def load(p, d=None):
    try:
        with open(p) as f:
            return json.load(f)
    except (OSError, ValueError):
        return d


def text(p):
    try:
        with open(p, errors="replace") as f:
            return f.read()
    except OSError:
        return ""


def norm(s):
    s = re.sub(r"0x[0-9a-f]+", "0x?", s)
    s = re.sub(r"\b[0-9a-f]{8,}\b", "?", s)
    s = re.sub(r"\[([^\]:]+):\d+[^\]]*\]", r"[\1]", s)
    s = re.sub(r"\(\d+\)", "(?)", s)
    s = re.sub(r"\(\d+\)", "(?)", s)
    return re.sub(r"\s+", " ", s).strip()


def parse_ips(p):
    raw = text(p)
    head, _, body = raw.partition("\n")
    try:
        h, b = json.loads(head), json.loads(body)
    except ValueError:
        return None
    imgs = b.get("usedImages") or []
    exc = b.get("exception") or {}
    th = b.get("threads") or []
    ft = b.get("faultingThread", 0)
    frames = th[ft].get("frames", []) if ft < len(th) else []

    def fr(f):
        im = imgs[f["imageIndex"]] if 0 <= f.get("imageIndex", -1) < len(imgs) else {}
        name = im.get("name") or os.path.basename(im.get("path") or "") or "?"
        return name, f.get("symbol") or f"+{f.get('imageOffset', 0):#x}"
    fl = [fr(f) for f in frames]
    first = next((f for f in fl if f[1] not in ABORT_FRAMES and f[0] not in SYSTEM_LIBS), fl[0] if fl else ("?", "?"))
    term = b.get("termination") or {}
    asi = b.get("asi") or {}
    return {"proc": h.get("app_name") or b.get("procName"), "type": exc.get("type"), "signal": exc.get("signal"),
            "subtype": exc.get("subtype"), "first_frame": f"{first[0]} {first[1]}",
            "top": [f"{a} {s}" for a, s in fl[:8]], "termination": term.get("indicator"),
            "namespace": term.get("namespace"),
            "asi": "; ".join(" ".join(v) if isinstance(v, list) else str(v) for v in asi.values())[:400]}


def probes(run_dir):
    out = {}
    for p in glob.glob(os.path.join(run_dir, "probe-*.txt")):
        tag = int(re.search(r"probe-(\d+)", p).group(1))
        t = text(p)
        pids = (re.search(r"^pids (.*)$", t, re.M) or [None, ""])[1].split()
        ps = [l.split()[1:] for l in t.splitlines() if l.startswith("ps ")]
        # win: pid owner layer title WxH onscreen x y (older probes lack the last three: taken as on screen)
        wins = [(l.split("\t") + ["1", "?", "?"])[:8] for l in t.splitlines() if l.startswith("win ")]
        on = lambda w: w[5] == "1"
        placed = lambda w: on(w) and (w[6], w[7]) != ("0", "0")
        out[tag] = {"pids": pids, "ps": ps,
                    "windows": sum(1 for w in wins if w[2] == "0" and on(w)),
                    "status_items": sum(1 for w in wins if w[2] == "25" and placed(w)),
                    # D6: no MenuBarAgent on these images, so a status item exists but is never placed
                    "status_unplaced": sum(1 for w in wins if w[2] == "25" and not placed(w)),
                    "alerts": sum(1 for w in wins if w[2] == "8" and on(w)),
                    "prompts": sum(1 for l in t.splitlines() if l.startswith("prompt ")),
                    "other_windows": sum(1 for w in wins if w[2] not in ("0", "25", "8")),
                    "new": [l[4:] for l in t.splitlines() if l.startswith("new ")]}
    return out


def cpu_secs(t):  # ps time: [[hh:]mm:]ss.cc
    s = 0.0
    for part in t.split(":"):
        s = s * 60 + float(part)
    return s


def classify(lab, token, run_name):
    d = os.path.join(lab, "out", token)
    meta = load(os.path.join(d, "meta.json"), {})
    c = meta.get("catalog", {})
    r = {"token": token, "name": c.get("name"), "version": c.get("version"), "licence": c.get("licence"),
         "url": c.get("url"), "sha256": meta.get("download_sha256"), "size": meta.get("download_size") or c.get("size"),
         "kind": meta.get("kind"), "uses": ",".join(meta.get("uses") or []), "machos": len(meta.get("machos") or []),
         "translated": len(meta.get("to_translate") or []), "outcome": None, "signature": "", "detail": ""}
    if meta.get("kind") in (None, "no-app", "no-macho", "x86_64-only"):
        r.update(outcome="skip", detail=meta.get("kind") or "not prepared")
        return r
    tr = load(os.path.join(d, "translate.json")) if run_name == "run" else None
    if tr:
        r["translate_secs"] = tr.get("secs")
        r["m27aot"] = os.path.basename(os.path.dirname(tr.get("m27aot") or ""))  # which build (bin, bin-fix, ...)
        bad = [f for f in tr["files"] if f["rc"] != 0]
        traps = defaultdict(int)
        for f in tr["files"]:
            for k, v in ((f.get("report") or {}).get("unsupported_as_traps") or {}).items():
                traps[k] += v
        r["traps"] = ";".join(f"{k}={v}" for k, v in sorted(traps.items()))
        r["translate_failed_files"] = len(bad)
        main = tr["files"][0] if tr["files"] else None
        if main and main["rc"] in (124, 137, 143, -9, -15):
            # SIGKILL: the kernel's OOM killer at the scope's memory cap (translate_host's --mem); 124 or SIGTERM: the
            # time limit (or stopped at it by hand)
            why = "out of memory (scope memory cap)" if main["rc"] in (137, -9) else "timeout (time limit)"
            # the automatic profile of a slow translation (translate_host.py): the hottest named symbol
            pf = text(os.path.join(d, "translate", "00.perf.txt"))
            hot = next((re.sub(r"\s+-\s+-.*", "", l.split("[.] ", 1)[1]).strip()[:120] for l in pf.splitlines()
                        if "[.] " in l and not re.search(r"\[\.\] 0x[0-9a-f]+\s", l)), None)
            if hot:
                main = dict(main, tail=(main.get("tail") or []) + [f"perf: {hot}"])
            r.update(outcome="translate-fail", signature=f"translate {why}",
                     detail=f"stopped after {main['secs']} s: " + " / ".join(main.get("tail") or [])[-300:])
            return r
        if main and main["rc"] != 0:
            rep = main.get("report") or {}
            msg = rep.get("message") or " / ".join(main.get("tail") or [])
            r.update(outcome="translate-fail", signature=f"translate {main['result']}: {norm(msg)[:160]}",
                     detail=f"exit {main['rc']} {main['result']}: {msg[:300]}")
            return r
    elif run_name == "run-guest":
        gt = os.path.join(d, "guest-translate")
        r["translate_secs"] = (load(os.path.join(gt, "summary.json"), {}) or {}).get("secs")
        reps = [load(p, {}) for p in glob.glob(os.path.join(gt, "logs", "*.json"))]
        r["translate_failed_files"] = sum(1 for x in reps if not x.get("ok"))
    rd = os.path.join(d, run_name)
    vh = load(os.path.join(d, "verify-host.json"))
    if run_name == "run" and vh and not vh["valid"] and not os.path.exists(os.path.join(rd, "run.json")):
        bad = [f"{f['path']}: {f['verdict']}" for f in vh["files"] if f["verdict"].startswith("FAIL")]
        r.update(outcome="invalid-x86", signature="invalid test: untranslated x86 code present", verify_host="FAIL",
                 detail="host: " + "; ".join(bad)[:600])
        return r
    voids = sorted(glob.glob(rd + "-void-*"))
    if voids:  # earlier runs that the guest's panic/reboot voided (kept by batch.sh): noted in the row
        r["void_runs"] = len(voids)
    run = load(os.path.join(rd, "run.json"))
    if not run:
        r.update(outcome="not-run", detail="translated, not run yet")
        return r
    # the x86 proof: host side before the push, guest side after install; any FAIL voids the test
    for name, path in (("host", os.path.join(d, "verify-host.json")), ("guest", os.path.join(rd, "verify-guest.json"))):
        v = load(path)
        if v is None:
            if name == "guest" or run_name == "run":
                r[f"verify_{name}"] = "missing"
            continue
        r[f"verify_{name}"] = "ok" if v["valid"] else "FAIL"
        r["arm64_left"] = sum(1 for f in v["files"] if f["verdict"].startswith("arm64-left"))
        if not v["valid"]:
            bad = [f"{f['path']}: {f['verdict']}" for f in v["files"] if f["verdict"].startswith("FAIL")]
            r.update(outcome="invalid-x86", signature="invalid test: untranslated x86 code present",
                     detail=f"{name}: " + "; ".join(bad)[:600])
            return r
    exe = os.path.basename(meta.get("exe", ""))
    r["usage_keys"] = ",".join(k.replace("UsageDescription", "") for k in run.get("usage_keys") or [])
    ser = text(os.path.join(rd, "serial.txt"))
    pr = probes(rd)
    hb, ha = run.get("health_before", {}).get("procs", {}), run.get("health_after", {}).get("procs", {})
    if run.get("guest_panic") or "machine was reset" in json.dumps(run.get("probes")) or \
            (hb.get("WindowServer") and hb.get("WindowServer") != ha.get("WindowServer")):
        r.update(outcome="void", signature="guest panic/reboot during the run",
                 detail=(run.get("guest_panic") or "WindowServer restarted")[:300])
        return r
    ips = [x for x in (parse_ips(p) for p in sorted(glob.glob(os.path.join(rd, "*.ips")))) if x]
    mine = [x for x in ips if x["proc"] and (x["proc"] == exe or x["proc"] == os.path.splitext(meta["app"])[0])]
    others = [x for x in ips if x not in mine]
    err = text(os.path.join(rd, "app.err")) + "\n" + text(os.path.join(rd, "app.out"))
    # console lines of different processes can interleave: find the markers anywhere in a line
    crash_lines = [l[l.find("m27aot-crash["):] for l in (ser + "\n" + err).splitlines() if f"m27aot-crash[{exe}:" in l]
    rt_msgs = sorted({norm(l[l.find(f"m27aot[{exe}]"):]) for l in err.splitlines() + ser.splitlines()
                      if f"m27aot[{exe}]" in l and "]: signal " not in l})
    detail_lines = [l.strip() for l in ser.splitlines() if re.match(r"\s*\[\d+\] (sym|exception|note|msg) ", l)]
    r["windows_60"] = (pr.get(60) or {}).get("windows", 0)
    r["status_items_60"] = (pr.get(60) or {}).get("status_items", 0)
    alive = {t: bool(p["pids"]) for t, p in pr.items()}
    r["alive"] = "/".join("y" if alive.get(t) else "n" for t in (15, 30, 60))
    # system processes that crashed during the run (listed by at.sh, not copied): context, not the app's fault
    other = re.findall(r"^other (.+?)-\d{4}-\d\d-\d\d-[\d.]+\.ips$", text(os.path.join(rd, "reports.new")), re.M)
    r["other_crashes"] = ";".join(sorted({f"{x['proc']}:{x['signal']}" for x in others} | set(other)))
    job = text(os.path.join(rd, "launchd-job.txt"))
    ended = re.findall(r"exited due to (.+?), ran for (\d+)ms", job)
    spawned = "Successfully spawned" in job
    if ended:
        r["exit"] = f"{ended[0][0]} after {ended[0][1]} ms"
    # a signal exit counts only when the app died by itself before the 60 s probe: the quit step's SIGKILL
    # ("sent by kill") of an app that would not quit is ours
    if not mine and not crash_lines and ended and ended[0][0].startswith("SIG") and not alive.get(60) \
            and "sent by kill" not in ended[0][0]:
        r.update(outcome="crash", signature=f"{norm(ended[0][0])[:80]} (no crash report)",
                 detail=f"launchd: exited due to {ended[0][0]}, ran for {ended[0][1]} ms; " + err.strip()[-300:])
        return r
    if mine or crash_lines:
        sig_parts = []
        if crash_lines:
            m = re.search(r"\] (\w+)\(\d+\)", crash_lines[0])
            sig_parts.append(m.group(1) if m else "crash")
        elif mine:
            sig_parts.append(mine[0]["signal"] or mine[0]["type"] or "crash")
        if rt_msgs:
            sig_parts.append(rt_msgs[0].split("]: ", 1)[-1][:120])
        # what the app or the frameworks said on the way down: an AppKit/Foundation assertion, an uncaught exception,
        # a Rust panic or Swift fatal error. It names the cause far better than abort's frames do
        said = (err + "\n" + text(os.path.join(rd, "unified-errors.txt"))).splitlines()
        why = next((re.sub(r".*?(\*\*\* Assertion failure in .*)", r"\1", l) for l in said if "*** Assertion failure in" in l), None) \
            or next((l for l in said if re.search(r"Terminating app due to uncaught exception|Rust cannot catch foreign|"
                                                  r"panicked at|Fatal error:|EXCEPTIONS: throwing", l)), None) \
            or next((l.split(": ", 1)[-1] for l in detail_lines if " msg " in l and "abort() called" not in l), None)
        if mine:
            if mine[0]["first_frame"] and not mine[0]["first_frame"].startswith("? "):
                sig_parts.append(mine[0]["first_frame"])
            if mine[0]["asi"] and not why:
                sig_parts.append(norm(mine[0]["asi"])[:120])
        elif detail_lines and not why:
            sig_parts.append(norm(detail_lines[0])[:140])
        if why:
            sig_parts.append(norm(re.sub(r"^\S+ \S+ +\w+ +\S+\[[^\]]*\] (\[[^\]]*\] )?", "", why))[:140])
        r.update(outcome="crash", signature=" | ".join(sig_parts),
                 detail=" / ".join(([crash_lines[0]] if crash_lines else []) + rt_msgs[:2] + detail_lines[:3] +
                                   ([" < ".join(mine[0]["top"][:5])] if mine else []))[:900])
        return r
    own = "/" + meta["app"] + "/"
    new_apps = sorted({l.split("/")[-1] for p in pr.values() for l in p.get("new", []) if own not in l})
    if new_apps:
        r["spawned"] = ",".join(new_apps)
    said = [l.strip() for l in (err + "\n" + text(os.path.join(rd, "unified-errors.txt"))).splitlines()
            if l.strip() and not l.startswith("Timestamp")]
    if not any(alive.values()) and spawned and ended and ended[0][0] == "exit(0)":
        # started, left with status 0 before the first probe, no crash: ran and exited (one-shot). What it said
        # last tells a helper that did its job from an app that gave up (e.g. a missing dependency)
        r.update(outcome="one-shot", signature="",
                 detail=f"ran and exited (one-shot): exit(0) after {ended[0][1]} ms"
                 + (f"; brought up {r['spawned']}" if new_apps else "; no other app came up")
                 + (f"; last said: {' / '.join(said[-2:])[-240:]}" if said else ""))
        return r
    if not any(alive.values()) and spawned and ended and ended[0][0].startswith("exit("):
        r.update(outcome="exited", signature=f"exited by itself: {ended[0][0]}",
                 detail=f"launchd: exited due to {ended[0][0]}, ran for {ended[0][1]} ms; " + " / ".join(said[-2:])[-300:])
        return r
    if not any(alive.values()):
        open_txt = run.get("launch", "")
        sysl = text(os.path.join(rd, "unified-system.txt"))
        why = next((l for l in (err + "\n" + sysl).splitlines()
                    if re.search(r"dyld|Library not loaded|code signature|CODESIGN|bad CPU|Symbol not found|"
                                 r"not valid for use|Termination Reason|killed|denied", l, re.I)), "")
        if "rc=0" not in open_txt.splitlines()[0] if open_txt else True:
            why = why or open_txt
        r.update(outcome="launch-fail", signature=("launch: " + norm(why)[:160]) if why else "launch: never seen running",
                 detail=(why or open_txt)[:400])
        return r
    if not alive.get(60):
        r.update(outcome="exited", signature="exited without a crash" + (f": {ended[0][0]}" if ended else ""),
                 detail=(r.get("exit", "") + "; " + err.strip()[-300:]).strip("; "))
        return r
    p60 = pr[60]
    p35 = pr.get(35) or {}
    r["prompts"] = len(run.get("prompts") or [])
    r["status_unplaced_60"] = p60["status_unplaced"]
    note = (f"; {r['prompts']} permission prompt(s) seen (Escape sent)" if r["prompts"] else "") + \
        (f"; {len(voids)} earlier run(s) void (guest panic)" if voids else "")
    if p60["windows"] or p60["status_items"] or p35.get("windows"):
        r.update(outcome="runs", detail=f"{p60['windows']} windows, {p60['status_items']} status items at 60 s"
                 + (f", {p35['windows']} after a second open" if p35.get("windows") else "") + note)
        return r
    if p60["status_unplaced"] or p35.get("status_unplaced"):
        r.update(outcome="runs-menubar",
                 detail=f"menu-bar app; status item not placed (D6: no MenuBarAgent on this image){note}")
        return r
    spin = False
    try:
        a, b = pr[30]["ps"][0][2], p60["ps"][0][2]
        spin = cpu_secs(b) - cpu_secs(a) > 20
    except (KeyError, IndexError, ValueError):
        pass
    if spin:
        r.update(outcome="hung", signature="no window, spinning", detail="cpu time grew >20 s between 30 and 60 s")
    else:
        r.update(outcome="no-ui", signature="alive, no window or status item",
                 detail="LSUIElement" if meta.get("ui_element") else "")
    return r


def known_cause(lab, token, run_name, r):
    """LAB/known-causes.tsv: `regex<TAB>cause`, kept by hand as root causes are found. A failure whose signature,
    detail or console lines match gets that cause as its signature, so different symptoms of one bug group together
    (the raw signature stays in `symptom`)"""
    src = os.path.join(lab, "known-causes.tsv")
    if not os.path.exists(src):
        src = os.path.join(os.path.dirname(os.path.abspath(__file__)), "known-causes.tsv")
    rules = [l.split("\t", 1) for l in text(src).splitlines()
             if "\t" in l and not l.startswith("#")]
    if not rules or r["outcome"] in ("runs", "runs-menubar", "one-shot", "skip", "not-run"):
        return r
    d = os.path.join(lab, "out", token, run_name)
    hay = "\n".join([r.get("signature", ""), r.get("detail", ""), text(os.path.join(d, "serial.txt")),
                     text(os.path.join(d, "app.err")), text(os.path.join(d, "unified-errors.txt"))])
    for rx, cause in rules:
        if re.search(rx, hay):
            r["symptom"], r["signature"] = r["signature"], cause.strip()
            break
    return r


# what an app says when a privacy permission stops it (its own log lines or stderr)
TCC_STOP = re.compile(r"InputMonitoringDenied|needs (Input Monitoring|Accessibility|Screen Recording|Full Disk Access)|"
                      r"AXIsProcessTrusted|not trusted|System Permission Needed|accessibility (permission|access)|"
                      r"screen recording permission|kTCCService\w+.*(denied|not allowed)", re.I)


def with_tcc(lab, token, run_name, r):
    """asking tccd is noted, not an outcome: needs-tcc only when the app visibly stopped because of TCC (its own
    words say a permission is missing, or it left right after asking). Until #230 every request fails, so such an
    app is blocked by #230"""
    d = os.path.join(lab, "out", token, run_name)
    t = text(os.path.join(d, "tcc-requests.txt"))
    n = sum(1 for l in t.splitlines() if "REQUEST:" in l)
    r["tcc_requests"] = n
    if not n:
        return r
    # tccd keeps the service name private: the app's declared usage keys say what it may ask for
    keys = r.get("usage_keys") or ""
    note = f"asked TCC {n}x" + (f" (declares {keys})" if keys else "")
    said = [l for l in (text(os.path.join(d, "app.err")) + "\n" + text(os.path.join(d, "unified-errors.txt"))).splitlines()
            if TCC_STOP.search(l)]
    # a crash stays a crash (it is the translator's or the app's own failure); TCC is then a note
    stopped = bool(said) and r["outcome"] in ("runs", "runs-menubar", "no-ui", "hung", "exited", "one-shot")
    if r["outcome"] in ("exited", "one-shot") and n and not said:
        stopped = False  # left after asking, but nothing says the permission was why: keep what was seen
    if stopped:
        r["detail"] = f"{note}; stopped by TCC: {said[0].strip()[-160:]}; seen: {r['outcome']}: {r['detail']}"
        r["seen_outcome"] = r["outcome"]
        r.update(outcome="needs-tcc", signature="needs TCC (blocked by #230)")
    else:
        r["detail"] = (r.get("detail") or "") + f"; {note}"
    return r


def override(lab, token, r):
    """LAB/overrides.tsv: `token<TAB>outcome<TAB>reason`, kept by hand for what the logs cannot show (an app whose only
    window says a permission is missing: window titles need Screen Recording, which #230 blocks too)"""
    for l in text(os.path.join(lab, "overrides.tsv")).splitlines():
        f = l.split("\t")
        if len(f) >= 3 and f[0] == token and not l.startswith("#"):
            r["seen_outcome"], r["outcome"] = r["outcome"], f[1]
            if f[1] == "needs-tcc":
                r["signature"] = "needs TCC (blocked by #230)"
            r["detail"] = f"{f[2]} (set by hand from the screenshots); seen: {r['seen_outcome']}: {r['detail']}"
    return r


def main(lab, run_name):
    rows = []
    for d in sorted(glob.glob(os.path.join(lab, "out", "*"))):
        if not os.path.isfile(os.path.join(d, "meta.json")):
            continue
        t = os.path.basename(d)
        r = override(lab, t, known_cause(lab, t, run_name, with_tcc(lab, t, run_name, classify(lab, t, run_name))))
        json.dump(r, open(os.path.join(d, f"result{'' if run_name == 'run' else '-guest'}.json"), "w"), indent=1)
        rows.append(r)
    suffix = "" if run_name == "run" else "-guest"
    cols = ["token", "name", "version", "licence", "size", "kind", "uses", "machos", "translated", "translate_secs", "m27aot",
            "translate_failed_files", "traps", "outcome", "symptom", "tcc_requests", "verify_host", "verify_guest", "arm64_left", "exit", "spawned", "usage_keys", "void_runs", "prompts", "status_unplaced_60", "alive", "windows_60", "status_items_60", "signature",
            "other_crashes", "url", "sha256", "detail"]
    with open(os.path.join(lab, f"results{suffix}.csv"), "w", newline="") as f:
        w = csv.DictWriter(f, cols, extrasaction="ignore")
        w.writeheader(); w.writerows(rows)
    groups = defaultdict(list)
    for r in rows:
        if r["outcome"] not in ("runs", "runs-menubar", "one-shot", "skip", "not-run") and r["signature"]:
            groups[(r["outcome"], r["signature"])].append(r["token"])
    counts = defaultdict(int)
    for r in rows:
        counts[r["outcome"]] += 1
    md = [f"# arm64 app translation test: results{suffix}", "",
          "Apps translated from arm64 to x86_64 with m27aot (Cranelift backend) and run in a 26C62 test machine.",
          "Generated by tools/m27/translate/apptest/classify.py; per-app logs, reports and screenshots in out/TOKEN/.",
          "", "x86 proof: every file with Mach-O magic in each bundle is checked on the host before the push and in the "
          "guest after install: it must be thin x86_64 with a sha256 m27aot's output had at translation, and equal to "
          "no x86 slice of the original download (verify.py). A failure makes the app `invalid-x86` and it is not "
          "launched. Columns verify_host/verify_guest; arm64_left counts arm64 files m27aot did not translate "
          "(they cannot run on x86_64).",
          "", "Test machine only: privacy permissions (Accessibility, Input Monitoring, Screen Recording, Automation of "
          "System Events/Finder) are granted to each app's bundle id through the TCC database before it starts, a "
          "deliberate relaxation so apps are seen doing their job. Never on tester images. Other prompts (local "
          "network) are dismissed with the default.",
          "", "Outcomes: " + ", ".join(f"{k} {v}" for k, v in sorted(counts.items(), key=lambda kv: -kv[1])), "",
          "## Top blockers (identical failure signatures, by how many apps they block)", ""]
    for (o, s), toks in sorted(groups.items(), key=lambda kv: -len(kv[1])):
        md.append(f"- **{len(toks)}** {o}: `{s}` ({', '.join(toks[:12])}{' ...' if len(toks) > 12 else ''})")
    md += ["", "## Per app", "",
           "| app | version | licence | size MB | kind | uses | outcome | alive 15/30/60 | win/status | signature |",
           "|---|---|---|---|---|---|---|---|---|---|"]
    for r in sorted(rows, key=lambda r: r["size"] or 0):
        md.append(f"| {r['name']} ({r['token']}) | {r['version']} | {r['licence']} | "
                  f"{(r['size'] or 0) / 1e6:.1f} | {r['kind']} | {r['uses']} | {r['outcome']} | {r.get('alive', '')} | "
                  f"{r.get('windows_60', '')}/{r.get('status_items_60', '')} | "
                  f"{(r['signature'] or r['detail'] or '').replace('|', '/')[:140]}"
                  f"{' (+%d void run, guest panic)' % r['void_runs'] if r.get('void_runs') and r['signature'] else ''} |")
    for n in sorted(glob.glob(os.path.join(lab, "notes*.md"))):  # hand-written analysis (infrastructure, blockers)
        md += ["", text(n).rstrip()]
    open(os.path.join(lab, f"results{suffix}.md"), "w").write("\n".join(md) + "\n")
    print(f"{len(rows)} apps: " + ", ".join(f"{k} {v}" for k, v in sorted(counts.items())))


if __name__ == "__main__":
    if len(sys.argv) < 2:
        print(__doc__, file=sys.stderr); sys.exit(2)
    main(sys.argv[1], sys.argv[sys.argv.index("--run") + 1] if "--run" in sys.argv else "run")
