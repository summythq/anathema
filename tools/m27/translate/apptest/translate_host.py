#!/usr/bin/env python3
"""Translate a prepared app on the Linux host, with the same m27aot command line the in-guest daemon uses
(crates/anathema-translate/src/daemon.rs, PR #197): --backend cranelift, --name <file name>, --report JSON,
--work, a temporary -o renamed on success, --ident <file name> only for an unsigned input (a signed one keeps its
identifier and entitlements).

usage: translate_host.py LAB TOKEN [--m27aot PATH] [--timeout SECS] [--mem GB] [--jobs N] [--nice N]

LAB/apps/TOKEN/thin/X.app (prepare.py) is copied (reflink) to LAB/apps/TOKEN/test/X.app and every arm64 file
listed in meta.json's to_translate is translated in place there.
Per file: LAB/out/TOKEN/translate/NN.report.json (m27aot's own report) and NN.log (its stderr); the summary goes
to LAB/out/TOKEN/translate.json. One failed file does not stop the others (the daemon does the same).
"""
import hashlib, json, os, shutil, subprocess, sys, time

EXIT = {0: "ok", 2: "unsupported", 3: "failed", 4: "resources"}


def opt(a, n, d, k=str):
    return k(a[a.index(n) + 1]) if n in a else d


def profile(f, out, lab):
    """the m27aot process translating `f`: 5 s of `perf record` (no call graph), its top symbols to `out`"""
    try:
        pid = None
        for p in filter(str.isdigit, os.listdir("/proc")):
            try:
                argv = open(f"/proc/{p}/cmdline", "rb").read().split(b"\0")
            except OSError:
                continue
            if len(argv) > 1 and argv[0].endswith(b"/m27aot") and argv[1] == os.fsencode(f):
                pid = p
                break
        if not pid:
            return
        data = os.path.join(lab, "tmp", "translate.perf")
        subprocess.run(["perf", "record", "-F", "199", "-p", pid, "-o", data, "--", "sleep", "5"],
                       capture_output=True, timeout=60)
        rep = subprocess.run(["perf", "report", "-i", data, "--stdio", "--sort", "symbol"], capture_output=True,
                             text=True, timeout=120).stdout
        top = [l.rstrip()[:220] for l in rep.splitlines() if l.strip() and not l.startswith("#")][:12]
        rss = open(f"/proc/{pid}/status").read().split("VmRSS:")[1].split("\n")[0].strip()
        with open(out, "w") as o:
            o.write(f"rss {rss}\n" + "\n".join(top) + "\n")
        os.remove(data)
    except Exception as e:  # diagnostics only: never fail the translation over it
        with open(out, "w") as o:
            o.write(f"profile failed: {e}\n")


def main(a):
    lab, token = a[0], a[1]
    m27 = opt(a, "--m27aot", os.path.join(lab, "bin", "m27aot"))
    tmo, mem, jobs = opt(a, "--timeout", 900, int), opt(a, "--mem", 8, int), opt(a, "--jobs", 4, int)
    nice = opt(a, "--nice", 15, int)
    out = os.path.join(lab, "out", token)
    meta = json.load(open(os.path.join(out, "meta.json")))
    app = os.path.join(lab, "apps", token, "test", meta["app"])
    shutil.rmtree(os.path.dirname(app), ignore_errors=True); os.makedirs(os.path.dirname(app))
    subprocess.run(["cp", "-a", "--reflink=auto", os.path.join(lab, "apps", token, "thin", meta["app"]), app], check=True)
    td = os.path.join(out, "translate"); shutil.rmtree(td, ignore_errors=True); os.makedirs(td)
    work_root = os.path.join(lab, "tmp", "work-" + token)
    env = dict(os.environ, TMPDIR=os.path.join(lab, "tmp"))
    env.pop("M27AOT_CL_VMEM", None)
    res, t_all = [], time.time()
    # the main executable first, then the rest by size (small first), as a failure early says the most
    files = sorted(meta["to_translate"], key=lambda p: (p != meta["exe"], next(
        (m["size"] for m in meta["machos"] if m["path"] == p), 0)))
    for i, rel in enumerate(files):
        f = os.path.join(app, rel)
        name = os.path.basename(rel)
        rep, log = os.path.join(td, f"{i:02d}.report.json"), os.path.join(td, f"{i:02d}.log")
        ident = subprocess.run([m27, "--dump-ident", f], capture_output=True, text=True).stdout.strip()
        tmp, work = f + ".m27aot.part", f"{work_root}-{i}"
        cmd = [m27, f, "-o", tmp, "--work", work, "--report", rep, "--backend", "cranelift", "--name", name]
        if not ident:
            cmd += ["--ident", name]
        # memory cap in its own scope: a runaway translation must not push the owner's desktop into swap
        wrap = ["systemd-run", "--user", "--scope", "-q", "-p", f"MemoryMax={mem}G", "-p", "MemorySwapMax=0",
                "nice", "-n", str(nice), "timeout", str(tmo)]
        t0 = time.time()
        with open(log, "w") as lf:
            lf.write(" ".join(cmd) + "\n")
            lf.flush()
            pr = subprocess.Popen(wrap + cmd + ["--jobs", str(jobs)], stdout=lf, stderr=subprocess.STDOUT, env=env)
            profiled = False
            while pr.poll() is None:
                time.sleep(2)
                if not profiled and time.time() - t0 > 150:
                    # a slow translation: which pass is it in? 5 s of perf, the hottest symbols beside the log
                    profiled = True
                    profile(f, os.path.join(td, f"{i:02d}.perf.txt"), lab)
            rc = pr.returncode
        secs = round(time.time() - t0, 1)
        shutil.rmtree(work, ignore_errors=True)
        r = {"file": rel, "rc": rc, "result": EXIT.get(rc, "timeout" if rc == 124 else "killed" if rc in (137, -9)
             else f"error-{rc}"), "secs": secs, "signed_input": bool(ident)}
        try:
            r["report"] = json.load(open(rep))
        except (OSError, ValueError):
            r["report"] = None
        if rc == 0 and os.path.exists(tmp):
            os.chmod(tmp, os.stat(f).st_mode & 0o7777)
            os.replace(tmp, f)
            # what m27aot wrote, for verify.py: only files with a recorded hash may be x86 code in the test
            with open(f, "rb") as fh:
                r["out_sha256"] = hashlib.sha256(fh.read()).hexdigest()
        else:
            if os.path.exists(tmp):
                os.remove(tmp)
            with open(log, errors="replace") as lf:
                r["tail"] = [l.rstrip() for l in lf.readlines()[-6:]]
        res.append(r)
        print(f"  {rel}: {r['result']} in {secs}s", flush=True)
    s = {"files": res, "secs": round(time.time() - t_all, 1), "m27aot": m27,
         "ok": all(r["rc"] == 0 for r in res), "main_ok": bool(res) and res[0]["rc"] == 0}
    json.dump(s, open(os.path.join(out, "translate.json"), "w"), indent=1)
    return 0 if s["ok"] else 1


if __name__ == "__main__":
    if len(sys.argv) < 3:
        print(__doc__, file=sys.stderr); sys.exit(2)
    sys.exit(main(sys.argv[1:]))
