#!/usr/bin/env python3
"""Fetch one catalog app, unpack it on the Linux host and take stock of its Mach-O files.

usage: prepare.py LAB TOKEN [--keep-download]

  LAB/dl/TOKEN/<file>        the download (sha256 checked against the cask; deleted after unpacking unless kept)
  LAB/apps/TOKEN/x/          the unpacked archive (deleted once the .app is taken out)
  LAB/apps/TOKEN/orig/X.app  the app as shipped
  LAB/apps/TOKEN/thin/X.app  what gets translated: a reflinked copy; for a universal app every Mach-O with an arm64
                             slice is thinned to that slice, so the translator sees what an arm64-only app gives it
  LAB/out/TOKEN/meta.json    catalog entry, kind (arm64-only / universal-thinned / x86_64-only / no-macho),
                             and every Mach-O: path, archs, file type, role, encrypted, notable libraries

No Apple tools: bsdtar for zip/tar, 7-Zip for .dmg (UDIF with HFS+ or APFS inside), llvm-lipo for thinning.
Archives are untrusted: each goes into its own empty folder; bsdtar refuses absolute and .. paths by default.
"""
import hashlib, json, os, shutil, struct, subprocess, sys, time

UA = "arm64-apptest/0.1 (generic client)"
CPU = {0x01000007: "x86_64", 0x0100000C: "arm64", 7: "i386", 12: "arm"}
FT = {2: "execute", 6: "dylib", 8: "bundle", 7: "dylinker", 11: "kext"}
NOTABLE = {"libswiftCore": "swift", "SwiftUI": "swiftui", "AppKit": "appkit", "Electron Framework": "electron",
           "QtCore": "qt", "FlutterMacOS": "flutter", "libgo": "go", "Sparkle": "sparkle", "UIKit": "catalyst",
           "JavaScriptCore": "jsc", "WebKit": "webkit", "Metal": "metal", "libmono": "mono", "libpython": "python",
           "libjvm": "java", "libcef": "cef", "CoreML": "coreml"}


def run(*a, **k):
    return subprocess.run(list(a), check=True, **k)


def slices(data):
    """[(arch, cpusubtype, offset, size)] of a Mach-O or fat file, [] when it is neither"""
    if len(data) < 32:
        return []
    m = struct.unpack(">I", data[:4])[0]
    if m in (0xCAFEBABE, 0xCAFEBABF):
        n = struct.unpack(">I", data[4:8])[0]
        if n == 0 or n > 30:  # Java class files share this magic
            return []
        out, w = [], 32 if m == 0xCAFEBABF else 20
        for i in range(n):
            o = 8 + i * w
            if m == 0xCAFEBABF:
                ct, st, off, size = struct.unpack(">iiQQ", data[o:o + 24])
            else:
                ct, st, off, size = struct.unpack(">iiII", data[o:o + 16])
            out.append((arch_name(ct & 0xFFFFFFFF, st), off, size))
        return out
    if struct.unpack("<I", data[:4])[0] == 0xFEEDFACF:
        ct, st = struct.unpack("<iI", data[4:12])
        return [(arch_name(ct & 0xFFFFFFFF, st), 0, len(data))]
    return []


def arch_name(ct, st):
    if ct == 0x0100000C and (st & 0xFFFFFF) == 2:
        return "arm64e"
    return CPU.get(ct, hex(ct))


def load_commands(data, off):
    """file type, dylib names, encrypted? for the thin 64-bit Mach-O at off"""
    if struct.unpack("<I", data[off:off + 4])[0] != 0xFEEDFACF:
        return None, [], False
    ft, ncmds, sz = struct.unpack("<III", data[off + 12:off + 24])
    p, end, libs, enc = off + 32, off + 32 + sz, [], False
    for _ in range(ncmds):
        if p + 8 > end:
            break
        cmd, cs = struct.unpack("<II", data[p:p + 8])
        if cs < 8:
            break
        if cmd in (0xC, 0x80000018, 0x8000001F, 0x80000023):
            no = struct.unpack("<I", data[p + 8:p + 12])[0]
            libs.append(data[p + no:p + cs].split(b"\0")[0].decode("utf-8", "replace"))
        elif cmd == 0x2C:
            enc = struct.unpack("<I", data[p + 16:p + 20])[0] != 0
        p += cs
    return FT.get(ft, str(ft)), libs, enc


def role(rel):
    parts = rel.split("/")
    if "PlugIns" in parts or "Extensions" in parts:
        return "plugin"
    if "XPCServices" in parts:
        return "xpc"
    if "LoginItems" in parts or "Helpers" in parts or "Library" in parts:
        return "helper"
    if "Frameworks" in parts:
        return "framework"
    if len(parts) >= 3 and parts[-2] == "MacOS" and parts[0] == "Contents":
        return "macos"
    return "other"


def inventory(app):
    """every regular Mach-O file in the bundle (links skipped, as the daemon's scan does)"""
    out = []
    for d, dirs, files in os.walk(app):
        for f in files:
            p = os.path.join(d, f)
            if os.path.islink(p) or not os.path.isfile(p):
                continue
            with open(p, "rb") as fh:
                head = fh.read(4096)
            if not slices(head) and len(head) >= 32:
                continue
            with open(p, "rb") as fh:
                data = fh.read()
            sl = slices(data)
            if not sl:
                continue
            arm = next((s for s in sl if s[0] in ("arm64", "arm64e")), sl[0])
            ft, libs, enc = load_commands(data, arm[1])
            notable = sorted({v for k, v in NOTABLE.items() if any(k in l for l in libs)})
            out.append({"path": os.path.relpath(p, app), "archs": [s[0] for s in sl], "type": ft,
                        "role": role(os.path.relpath(p, app)), "encrypted": enc, "size": len(data),
                        "uses": notable})
    out.sort(key=lambda m: m["path"])
    return out


def main_exe(app):
    import plistlib
    try:
        with open(os.path.join(app, "Contents/Info.plist"), "rb") as f:
            # some apps ship an XML plist with leading whitespace (Lite XL), which plistlib refuses
            info = plistlib.loads(f.read().lstrip())
    except Exception:
        info = {}
    return info, "Contents/MacOS/" + str(info.get("CFBundleExecutable") or os.path.basename(app)[:-4])


def download(lab, c, d):
    os.makedirs(d, exist_ok=True)
    f = os.path.join(d, os.path.basename(c["url"].split("?")[0]))
    if not os.path.exists(f):
        run("curl", "-sSfL", "--retry", "2", "-A", UA, "-o", f + ".part", c["url"])
        os.replace(f + ".part", f)
    h = hashlib.sha256()
    with open(f, "rb") as fh:
        for b in iter(lambda: fh.read(1 << 20), b""):
            h.update(b)
    got = h.hexdigest()
    if c.get("sha256") not in (None, "no_check", got):
        raise SystemExit(f"sha256 mismatch: {got} != {c['sha256']}")
    return f, got


def unpack(f, x):
    shutil.rmtree(x, ignore_errors=True); os.makedirs(x)
    low = f.lower()
    if low.endswith(".dmg"):
        # 7-Zip opens UDIF, then the HFS+/APFS volume in it; -snl keeps symlinks (frameworks are full of them)
        r = subprocess.run(["7z", "x", "-snl", "-y", "-o" + x, f], capture_output=True, text=True)
        if r.returncode not in (0, 1, 2):
            raise SystemExit("7z: " + r.stdout[-500:] + r.stderr[-500:])
        return r.returncode
    run("bsdtar", "-xf", f, "-C", x)
    return 0


def find_app(x, name):
    hits = []
    for d, dirs, files in os.walk(x):
        for n in list(dirs):
            if n.endswith(".app"):
                hits.append(os.path.join(d, n)); dirs.remove(n)
    want = [h for h in hits if os.path.basename(h) == os.path.basename(name)]
    return (want or hits or [None])[0]


def main(lab, token, keep):
    cat = {c["token"]: c for c in json.load(open(os.path.join(lab, "catalog.json")))}
    c = cat[token]
    out, base = os.path.join(lab, "out", token), os.path.join(lab, "apps", token)
    os.makedirs(out, exist_ok=True)
    meta = {"catalog": c, "prepared": int(time.time())}
    t0 = time.time()
    f, sha = download(lab, c, os.path.join(lab, "dl", token))
    meta.update(download_sha256=sha, download_size=os.path.getsize(f), download_secs=round(time.time() - t0, 1))
    x = os.path.join(base, "x")
    meta["unpack_rc"] = unpack(f, x)
    app = find_app(x, c["app"])
    if not app:
        # some releases wrap the app once more (Gearboy: a zip holding Gearboy.app.zip): one more level
        inner = [os.path.join(d, f) for d, _, fs in os.walk(x) for f in fs
                 if f.lower().endswith((".zip", ".dmg", ".tar.gz", ".tgz", ".tar.xz", ".tar.bz2"))]
        for i, f in enumerate(inner[:3]):
            unpack(f, os.path.join(x, f"inner-{i}"))
        app = find_app(x, c["app"])
    if not app:
        meta["kind"] = "no-app"
        json.dump(meta, open(os.path.join(out, "meta.json"), "w"), indent=1)
        print(f"{token}: no .app in the download"); return 1
    orig = os.path.join(base, "orig", os.path.basename(app))
    shutil.rmtree(os.path.dirname(orig), ignore_errors=True); os.makedirs(os.path.dirname(orig))
    os.rename(app, orig)
    shutil.rmtree(x)
    if not keep:
        shutil.rmtree(os.path.join(lab, "dl", token))
    info, exe = main_exe(orig)
    machos = inventory(orig)
    m = next((m for m in machos if m["path"] == exe), None)
    if not m:
        # the bundle's executable is a launcher script (Gearboy: run.sh execs Contents/MacOS/gearboy): the app is the
        # Mach-O beside it, which is what runs and what crash lines name
        cand = [x for x in machos if x["role"] == "macos" and x["type"] == "execute"]
        if len(cand) == 1:
            meta["launcher"], exe, m = exe, cand[0]["path"], cand[0]
    meta.update(app=os.path.basename(orig), exe=exe, bundle_id=info.get("CFBundleIdentifier"),
                app_version=info.get("CFBundleShortVersionString"), min_os=info.get("LSMinimumSystemVersion"),
                ui_element=bool(info.get("LSUIElement")), machos=machos)
    meta["exe"] = exe
    if not m:
        meta["kind"] = "no-macho"
    elif "x86_64" not in m["archs"]:
        meta["kind"] = "arm64-only"
    elif any(a.startswith("arm64") for a in m["archs"]):
        meta["kind"] = "universal-thinned"
    else:
        meta["kind"] = "x86_64-only"
    meta["encrypted"] = any(mm["encrypted"] for mm in machos)
    meta["uses"] = sorted({u for mm in machos for u in mm["uses"]})
    test = os.path.join(base, "thin", os.path.basename(orig))
    shutil.rmtree(os.path.dirname(test), ignore_errors=True); os.makedirs(os.path.dirname(test))
    run("cp", "-a", "--reflink=auto", orig, test)
    thinned = 0
    # every Mach-O with an arm64 slice is thinned and translated, also in an arm64-only app: its bundled universal
    # frameworks (often Sparkle) would otherwise run the developer's own x86_64 code (the daemon leaves such files
    # native by design; this test must not run them)
    if meta["kind"] in ("universal-thinned", "arm64-only"):
        for mm in machos:
            arm = [a for a in mm["archs"] if a.startswith("arm64")]
            if len(mm["archs"]) > 1 and arm:
                p = os.path.join(test, mm["path"])
                run("llvm-lipo", p, "-thin", "arm64" if "arm64" in arm else arm[0], "-output", p + ".thin")
                os.chmod(p + ".thin", os.stat(p).st_mode & 0o7777); os.replace(p + ".thin", p); thinned += 1
    meta["thinned_files"] = thinned
    to_translate = [mm["path"] for mm in machos if any(a.startswith("arm64") for a in mm["archs"])]
    meta["to_translate"] = to_translate
    json.dump(meta, open(os.path.join(out, "meta.json"), "w"), indent=1)
    print(f"{token}: {meta['kind']}, {len(machos)} Mach-O, {len(to_translate)} to translate, uses {meta['uses']}")
    return 0


if __name__ == "__main__":
    if len(sys.argv) < 3:
        print(__doc__, file=sys.stderr); sys.exit(2)
    sys.exit(main(sys.argv[1], sys.argv[2], "--keep-download" in sys.argv))
