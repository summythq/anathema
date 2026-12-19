#!/usr/bin/env python3
"""Catalog of free, directly downloadable macOS apps for the arm64 app translation test (running arm64-only Mac apps, translated).

Source: Homebrew's public cask API (one JSON file). Kept: casks that install exactly one .app from a GitHub
release asset (open source, no App Store FairPlay, no account), not deprecated, no .pkg/installer, nothing that
mentions kernel or system extensions, drivers or VPNs. Sizes come from one HEAD request per URL (one at a time,
with a pause), licences from the GitHub API (only repositories with an SPDX licence are kept for testing).

usage: catalog.py build LAB [--heads N] [--licences N]   refresh LAB/catalog.json (cached requests are reused)
       catalog.py next LAB N [--min-mb X] [--max-mb Y] [--arm-first]
                                                 the next N untested apps, smallest first (--arm-first: apps with a
                                                 separate arm64 download first), one token per line
"""
import json, os, re, subprocess, sys, time, urllib.request

UA = "arm64-apptest/0.1 (catalog; generic client)"
API = "https://formulae.brew.sh/api/cask.json"
GH = re.compile(r"https://github\.com/([^/]+)/([^/]+)/releases/download/")
ARCHIVES = (".zip", ".dmg", ".tar.gz", ".tgz", ".tar.bz2", ".tbz", ".tar.xz", ".txz")
# words that mean the app brings a driver, a kernel/system/network extension or a VPN: not for this test
EXCLUDE = re.compile(r"\b(kext|kernel extension|system extension|network extension|driver|virtual (audio|camera|"
                     r"display|machine)|hypervisor|virtuali[sz]ation|fuse|wireguard)\b|vpn", re.I)  # vpn: also OpenVPN
# licences that allow running a modified (recompiled) copy for testing
OPEN = {"MIT", "BSD-2-Clause", "BSD-3-Clause", "Apache-2.0", "GPL-2.0", "GPL-3.0", "AGPL-3.0", "LGPL-2.1",
        "LGPL-3.0", "MPL-2.0", "ISC", "Unlicense", "0BSD", "Zlib", "WTFPL", "CC0-1.0", "BSL-1.0", "EPL-2.0",
        "Artistic-2.0", "GPL-2.0-only", "GPL-3.0-only", "GPL-2.0-or-later", "GPL-3.0-or-later", "EUPL-1.2"}


def load(p, default):
    try:
        with open(p) as f:
            return json.load(f)
    except (OSError, ValueError):
        return default


def save(p, v):
    tmp = p + ".tmp"
    with open(tmp, "w") as f:
        json.dump(v, f, indent=1, sort_keys=True)
    os.replace(tmp, p)


def fetch_api(lab):
    p = os.path.join(lab, "cache", "cask.json")
    if not os.path.exists(p) or time.time() - os.path.getmtime(p) > 7 * 86400:
        req = urllib.request.Request(API, headers={"User-Agent": UA})
        with urllib.request.urlopen(req, timeout=120) as r, open(p + ".tmp", "wb") as f:
            f.write(r.read())
        os.replace(p + ".tmp", p)
    return load(p, [])


def candidates(casks):
    out = []
    for k in casks:
        if k.get("deprecated") or k.get("disabled"):
            continue
        url = k.get("url") or ""
        m = GH.match(url)
        if not m or not url.lower().endswith(ARCHIVES):
            continue
        apps, bad = [], False
        for a in k.get("artifacts") or []:
            if set(a) & {"pkg", "installer", "suite"}:
                bad = True
            apps += [x for x in a.get("app", []) if isinstance(x, str)]
            for u in a.get("uninstall") or []:
                if isinstance(u, dict) and set(u) & {"kext", "pkgutil"}:
                    bad = True
        text = " ".join(str(x) for x in (k.get("desc"), k.get("caveats"), " ".join(k.get("name") or [])))
        if bad or len(apps) != 1 or EXCLUDE.search(text):
            continue
        helpers = any("launchctl" in u for a in k.get("artifacts") or [] for u in (a.get("uninstall") or [])
                      if isinstance(u, dict))
        intel = {v.get("url") for v in (k.get("variations") or {}).values() if isinstance(v, dict)} - {None}
        out.append({
            "token": k["token"], "name": (k.get("name") or [k["token"]])[0], "version": k.get("version"),
            "url": url, "sha256": k.get("sha256"), "homepage": k.get("homepage"), "desc": k.get("desc"),
            "app": apps[0], "repo": f"{m.group(1)}/{m.group(2)}", "launchd_helpers": helpers,
            # the API's main url is the arm64 build; a different intel url means a per-arch download
            "per_arch_download": bool(intel and url not in intel),
        })
    return out


def head(url):
    req = urllib.request.Request(url, method="HEAD", headers={"User-Agent": UA})
    try:
        with urllib.request.urlopen(req, timeout=60) as r:
            n = r.headers.get("Content-Length")
            return {"status": r.status, "size": int(n) if n else None, "at": int(time.time())}
    except Exception as e:  # recorded, so a dead link is not asked again on every build
        return {"status": getattr(e, "code", None) or str(e)[:80], "size": None, "at": int(time.time())}


def licence(repo):
    r = subprocess.run(["gh", "api", f"repos/{repo}", "--jq", ".license.spdx_id // \"none\""],
                       capture_output=True, text=True, timeout=60)
    if r.returncode != 0:
        if "rate limit" in r.stderr.lower():
            return None
        return "error"
    return r.stdout.strip() or "none"


def build(lab, max_heads, max_lic):
    casks = fetch_api(lab)
    cands = candidates(casks)
    hp, lp = os.path.join(lab, "cache", "heads.json"), os.path.join(lab, "cache", "licences.json")
    heads, lics = load(hp, {}), load(lp, {})
    n = 0
    for c in cands:
        if c["url"] in heads or n >= max_heads:
            continue
        heads[c["url"]] = head(c["url"]); n += 1
        if n % 20 == 0:
            save(hp, heads)
        time.sleep(1.5)
    save(hp, heads)
    for c in cands:
        h = heads.get(c["url"]) or {}
        c["size"] = h.get("size")
        c["head_status"] = h.get("status")
    # licences only for what is reachable, smallest first: they are what gets tested next
    n = 0
    for c in sorted(cands, key=lambda c: c["size"] or 1 << 62):
        if c["repo"] in lics or n >= max_lic or not c["size"]:
            continue
        v = licence(c["repo"])
        if v is None:
            print("github rate limit; stopping licence lookups", file=sys.stderr)
            break
        lics[c["repo"]] = v; n += 1
        time.sleep(0.5)
    save(lp, lics)
    for c in cands:
        c["licence"] = lics.get(c["repo"])
        c["testable"] = bool(c["size"]) and c["licence"] in OPEN
    cands.sort(key=lambda c: (c["size"] or 1 << 62, c["token"]))
    save(os.path.join(lab, "catalog.json"), cands)
    with open(os.path.join(lab, "catalog.tsv"), "w") as f:
        f.write("token\tname\tversion\tlicence\tsize\tper_arch\turl\tsha256\n")
        for c in cands:
            f.write(f"{c['token']}\t{c['name']}\t{c['version']}\t{c['licence']}\t{c['size']}\t"
                    f"{int(c['per_arch_download'])}\t{c['url']}\t{c['sha256']}\n")
    t = sum(c["testable"] for c in cands)
    print(f"{len(cands)} candidates, {sum(bool(c['size']) for c in cands)} with a size, {t} testable "
          f"(open licence), {len(heads)} heads cached, {len(lics)} licences cached")


def nxt(lab, n, lo, hi, arm_first=False):
    cat = load(os.path.join(lab, "catalog.json"), [])
    if arm_first:  # a separate arm64 download is usually an arm64-only build: the case the translator exists for
        cat.sort(key=lambda c: (not c["per_arch_download"], c["size"] or 1 << 62))
    done = set(os.listdir(os.path.join(lab, "out"))) if os.path.isdir(os.path.join(lab, "out")) else set()
    k = 0
    for c in cat:
        if k >= n:
            break
        if c["testable"] and c["token"] not in done and lo <= c["size"] / 1e6 <= hi:
            print(c["token"]); k += 1


def opt(args, name, default, kind):
    return kind(args[args.index(name) + 1]) if name in args else default


if __name__ == "__main__":
    a = sys.argv[1:]
    if len(a) >= 2 and a[0] == "build":
        build(a[1], opt(a, "--heads", 10 ** 6, int), opt(a, "--licences", 10 ** 6, int))
    elif len(a) >= 3 and a[0] == "next":
        nxt(a[1], int(a[2]), opt(a, "--min-mb", 0.0, float), opt(a, "--max-mb", 1e9, float), "--arm-first" in a)
    else:
        print(__doc__, file=sys.stderr); sys.exit(2)
