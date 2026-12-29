#!/usr/bin/env python3
"""Would the installed 0.1.0, 0.1.1 and 0.1.2 accept this app release? Needs only the public key, which is in the source.

  check-app-update.py DIR REVOKED_DIR        before publishing: DIR has manifest.json, manifest.json.sig, Anathema.app.tar;
                                             REVOKED_DIR has revoked.json and revoked.json.sig
  check-app-update.py --online [REPO]        after publishing: asks GitHub the way the app does and checks what it gets
  --key BASE64                               another public key, for rehearsals
  --from X.Y.Z                               the app version that is installed (default 0.1.0: all three releases have that)

Those three releases ship the same app and the same root helper, byte for byte. The rules here are theirs, from
crates/anathema-update (manifest.rs, revoked.rs, app.rs) and AnathemaKit (Update.swift, SystemUpdate.swift) at
installer-v0.1.2. They are written down a second time on purpose: later changes of the code don't reach installed PCs.

Exit 0 and the line "this would be accepted by 0.1.0 to 0.1.2" only when every check passed.
"""
import base64, hashlib, io, json, pathlib, plistlib, re, struct, sys, tarfile, urllib.error, urllib.request

PROJECT_KEY = "bo++Osqea+ROdaIokT0764V8K63te7v+SF35kVCUTZw="
MACOS = (27, 3)
problems, warnings = [], []


def check(ok, what, why=""):
    print(f"  {'ok  ' if ok else 'FAIL'}  {what}" + (f": {why}" if why and not ok else ""))
    if not ok:
        problems.append(what)
    return ok


def warn(what):
    print(f"  NOTE  {what}")
    warnings.append(what)


# ---- Ed25519 (RFC 8032), so that no OpenSSL 3 is needed. Verifying only, nothing here is secret.
P = 2**255 - 19
L = 2**252 + 27742317777372353535851937790883648493
D = -121665 * pow(121666, P - 2, P) % P


def add(a, b):
    (x1, y1, z1, t1), (x2, y2, z2, t2) = a, b
    e, f = (y1 - x1) * (y2 - x2), (y1 + x1) * (y2 + x2)
    c, d = 2 * D * t1 * t2, 2 * z1 * z2
    e, f, g, h = f - e, d - c, d + c, f + e
    return e * f % P, g * h % P, f * g % P, e * h % P


def times(n, p):
    r = (0, 1, 1, 0)
    while n:
        if n & 1:
            r = add(r, p)
        p, n = add(p, p), n >> 1
    return r


def same(a, b):
    return (a[0] * b[2] - b[0] * a[2]) % P == 0 and (a[1] * b[2] - b[1] * a[2]) % P == 0


def point(raw):
    y = int.from_bytes(raw, "little")
    sign, y = y >> 255, y & (2**255 - 1)
    if y >= P:
        return None
    xx = (y * y - 1) * pow(D * y * y + 1, P - 2, P) % P
    x = pow(xx, (P + 3) // 8, P)
    if (x * x - xx) % P:
        x = x * pow(2, (P - 1) // 4, P) % P
    if (x * x - xx) % P or (x == 0 and sign):
        return None
    if x & 1 != sign:
        x = P - x
    return x, y, 1, x * y % P


BASE = point((4 * pow(5, P - 2, P) % P).to_bytes(32, "little"))


def signature_ok(message, text, key):
    try:
        sig = base64.b64decode(text.decode("ascii").strip(), validate=True)
    except ValueError:
        return False
    a, r = point(key), point(sig[:32]) if len(sig) == 64 else None
    if a is None or r is None:
        return False
    s = int.from_bytes(sig[32:], "little")
    zero = (0, 1, 1, 0)
    if s >= L or same(times(8, a), zero) or same(times(8, r), zero):
        return False
    k = int.from_bytes(hashlib.sha512(sig[:32] + key + message).digest(), "little") % L
    return same(times(s, BASE), add(r, times(k, a)))


# ---- the rules
def version(s):
    ok = isinstance(s, str) and re.fullmatch(r"(0|[1-9][0-9]{0,8})(\.(0|[1-9][0-9]{0,8})){2}", s, re.ASCII)
    return tuple(int(p) for p in s.split(".")) if ok else None


def loads(raw):
    def once(pairs):
        if len({k for k, _ in pairs}) != len(pairs):
            raise ValueError("a name is used twice")
        return dict(pairs)
    o = json.loads(raw.decode("utf-8"), object_pairs_hook=once)
    if not isinstance(o, dict):
        raise ValueError("not an object")
    return o


def integer(v):
    return isinstance(v, int) and not isinstance(v, bool)


def check_revoked(raw, sig, key, new):
    print("the list of withdrawn updates")
    if not check(signature_ok(raw, sig, key), "signed with the project's key"):
        return
    try:
        o = loads(raw)
    except ValueError as e:
        check(False, "readable", str(e))
        return
    lists = o.get("revoked")
    check(o.get("format") == 1 and integer(o.get("format")) and o.get("kind") == "revoked", "format 1, kind revoked")
    check(integer(o.get("serial")) and 1 <= o["serial"] <= 9 * 10**15 - 1, "a serial from 1")
    good = isinstance(lists, dict) and all(
        isinstance(lists.get(c), list) and all(version(v) for v in lists[c]) for c in ("system", "app", "drivers"))
    if check(good, "lists for system, app and drivers"):
        check(new not in lists["app"], f"app {new} is not withdrawn")


def macho_slices(b):
    """(offset, size) of the x86_64 slices, None when it is no program."""
    if b[:4] == b"\xcf\xfa\xed\xfe":
        return [(0, len(b))] if struct.unpack_from("<I", b, 4)[0] == 0x01000007 else []
    if b[:4] in (b"\xca\xfe\xba\xbe", b"\xca\xfe\xba\xbf"):
        wide, out = b[3] == 0xbf, []
        for i in range(struct.unpack_from(">I", b, 4)[0]):
            f = struct.unpack_from(">IIQQ" if wide else ">IIII", b, 8 + i * (32 if wide else 20))
            if f[0] == 0x01000007:
                out.append((f[2], f[3]))
        return out
    return None


def check_program(name, b, key):
    slices = macho_slices(b)
    if not check(bool(slices), f"{name} is translated to x86_64", "the arm64 build does not run on a PC"):
        return
    start, size = slices[0]
    m = b[start:start + size]
    n, off, minos, sign = struct.unpack_from("<I", m, 16)[0], 32, None, None
    for _ in range(n):
        cmd, length = struct.unpack_from("<II", m, off)
        if cmd == 0x32:
            v = struct.unpack_from("<I", m, off + 12)[0]
            minos = (v >> 16, v >> 8 & 255)
        elif cmd == 0x1d:
            sign = struct.unpack_from("<II", m, off + 8)
        off += length
    check(minos is None or minos <= MACOS, f"{name} runs on macOS {MACOS[0]}.{MACOS[1]}", f"it is built for {minos}")
    check(sign is not None and pages_ok(m, *sign), f"{name} is signed and was not changed afterwards")
    check(m.count(base64.b64encode(key)) >= 1, f"{name} has this public key", "it could not install the update after this one")
    for bad in sorted(set(re.findall(rb"/(?:Users|home)/(?!you/)[A-Za-z0-9._-]+", m)))[:3]:
        warn(f"{name} names a folder of the machine it was built on: {bad.decode()}")


def pages_ok(m, off, size):
    """Every page of the program against the code directory of its (ad hoc) signature."""
    s = m[off:off + size]
    if len(s) < 12 or struct.unpack_from(">I", s)[0] != 0xfade0cc0:
        return False
    for i in range(struct.unpack_from(">I", s, 8)[0]):
        kind, at = struct.unpack_from(">II", s, 12 + 8 * i)
        if kind != 0:
            continue
        cd = s[at:]
        hashes, slots, limit = struct.unpack_from(">I", cd, 16)[0], *struct.unpack_from(">II", cd, 28)
        length, algorithm, shift = cd[36], cd[37], cd[39]
        if algorithm != 2 or limit != off:
            return False
        page = 1 << shift
        return all(hashlib.sha256(m[p * page:min((p + 1) * page, limit)]).digest() == cd[hashes + p * length:hashes + (p + 1) * length]
                   for p in range(slots))
    return False


def leaves(link, links):
    """Whether following `link` (parts below the app) ever goes above the app."""
    at, todo, hops = [], list(link), 0
    while todo:
        part = todo.pop(0)
        if part in ("", "."):
            continue
        if part == "..":
            if not at:
                return True
            at.pop()
            continue
        at.append(part)
        to = links.get("/".join(at))
        if to is not None:
            hops += 1
            if to.startswith("/") or hops > 40:
                return True
            at.pop()
            todo = to.split("/") + todo
    return False


def check_tar(data, new, key):
    print("Anathema.app.tar")
    try:
        members = tarfile.open(fileobj=io.BytesIO(data), mode="r:").getmembers()
        t = tarfile.open(fileobj=io.BytesIO(data), mode="r:")
    except tarfile.TarError as e:
        check(False, "is a plain tar", str(e))
        return
    names, links, files, bad, total = set(), {}, {}, [], 0
    for m in members:
        parts = m.name.split("/")
        if parts[0] != "Anathema.app" or any(p in ("", ".", "..") for p in parts) or not (m.isdir() or m.isreg() or m.issym()) or m.issparse():
            bad.append(m.name)
            continue
        if len(parts) == 1:
            if not m.isdir():
                bad.append(m.name)
            continue
        rel = "/".join(parts[1:])
        if not m.isdir() and rel in names:
            bad.append(m.name + " (twice)")
        names.add(rel)
        if m.issym():
            links[rel] = m.linkname
        elif m.isreg():
            files[rel] = m
            total += m.size
    check(not bad, "only files, folders and links inside Anathema.app", ", ".join(bad[:3]))
    check(len(members) <= 4000 and total <= 512 << 20, "at most 4000 entries and 512 MiB unpacked", f"{len(members)} entries, {total} bytes")
    check(not any(leaves(r.split("/"), links) for r in links), "no link leads outside the app")
    read = lambda rel: t.extractfile(files[rel]).read() if rel in files else None
    try:
        info = plistlib.loads(read("Contents/Info.plist") or b"")
    except Exception as e:
        info = {}
        check(False, "Info.plist is readable", str(e))
    check(info.get("CFBundleIdentifier") == "net.summyt.anathema", "it is net.summyt.anathema")
    check(info.get("CFBundleShortVersionString") == new, f"the app calls itself {new}", str(info.get("CFBundleShortVersionString")))
    check(info.get("CFBundleExecutable") == "Anathema", "it starts Contents/MacOS/Anathema")
    least = tuple(int(p) for p in re.findall(r"\d+", str(info.get("LSMinimumSystemVersion", "0")))[:2])
    check(least <= MACOS, f"macOS {MACOS[0]}.{MACOS[1]} may open it", f"it asks for {least}")
    for name in ("Anathema", "anathema-update-helper", "anathema-flash"):
        rel = f"Contents/MacOS/{name}"
        if check(rel in files, f"{name} is there"):
            check(files[rel].mode & 0o111 == 0o111, f"{name} may be started")
            check_program(name, read(rel), key)
    # what the app's --self-check loads; without it the update is refused after the download
    for end in ("compat.json", "EBGaramond.ttf", "EBGaramond-Greek.ttf", "MartianMono.ttf", "Piazzolla-Regular.ttf", "Piazzolla-SemiBold.ttf", "PixelifySans-600.ttf"):
        check(any(r.endswith("/" + end) for r in files), f"{end} is in the app")


def check_release(raw, sig, tar, key, installed, tag=None):
    print("manifest.json")
    if not check(signature_ok(raw, sig, key), "signed with the project's key"):
        return None
    try:
        m = loads(raw)
    except ValueError as e:
        check(False, "readable", str(e))
        return None
    new = m.get("version")
    check(len(raw) <= 1 << 20 and len(sig) <= 4096, "small enough")
    check(m.get("format") == 1 and integer(m.get("format")) and m.get("kind") == "app" and m.get("macos") is None, "format 1, kind app, no macos")
    if not check(version(new) is not None, "a version like 0.1.3", repr(new)):
        return None
    if tag is not None:
        check(tag == f"app-v{new}", f"the release is tagged app-v{new}", tag)
    check(version(new) > version(installed), f"{new} is newer than the installed app {installed}")
    least = m.get("min_from")
    check(least is None or (version(least) is not None and version(least) <= version(installed)), f"min_from lets {installed} in", repr(least))
    check(all(isinstance(m.get(k, ""), str) for k in ("released", "notes")), "released and notes are text")
    files = m.get("files")
    if not check(isinstance(files, list) and len(files) == 1 and isinstance(files[0], dict), "exactly one file"):
        return new
    f = files[0]
    check((f.get("name"), f.get("target"), f.get("component")) == ("Anathema.app.tar", "app:Anathema.app", "app") and f.get("match") is None,
          "Anathema.app.tar for app:Anathema.app")
    check(integer(f.get("size")) and f["size"] == len(tar) and len(tar) <= 256 << 20, "the size fits, at most 256 MiB", f"{f.get('size')}, the file has {len(tar)}")
    check(f.get("sha256") == hashlib.sha256(tar).hexdigest(), "the sha256 fits")
    check_tar(tar, new, key)
    return new


# ---- asking GitHub as the app does
def fetch(url, accept="application/octet-stream"):
    r = urllib.request.Request(url, headers={"Accept": accept, "User-Agent": "Anathema-release-check"})
    with urllib.request.urlopen(r, timeout=60) as a:
        return a.read()


def online(repo, key, installed):
    api = f"https://api.github.com/repos/{repo}/releases"
    print(f"the releases of {repo}, without signing in")
    try:
        releases = json.loads(fetch(api + "?per_page=100", "application/vnd.github+json"))
    except (OSError, ValueError) as e:
        check(False, "GitHub answers", str(e))
        return
    apps = [r for r in releases if not r["draft"] and not r["prerelease"] and r["tag_name"].startswith("app-v") and version(r["tag_name"][5:])]
    if not check(bool(apps), "a published app-vX.Y.Z is among the newest 100 releases (not a draft, not a pre-release)"):
        return
    r = max(apps, key=lambda r: version(r["tag_name"][5:]))
    try:
        withdrawn = json.loads(fetch(api + "/tags/revoked", "application/vnd.github+json"))
    except urllib.error.HTTPError as e:
        withdrawn = None
        check(False, "the release `revoked` is published", f"GitHub answers {e.code}: missing, or still a draft. Nothing installs without it")

    def asset(release, name):
        url = next((a["browser_download_url"] for a in release["assets"] if a["name"] == name), None)
        return fetch(url) if check(url is not None and url.startswith("https://github.com/"), f"{release['tag_name']} has {name}") else None

    got = [asset(r, n) for n in ("manifest.json", "manifest.json.sig", "Anathema.app.tar")]
    new = check_release(*got, key, installed, r["tag_name"]) if None not in got else None
    if withdrawn:
        lists = [asset(withdrawn, n) for n in ("revoked.json", "revoked.json.sig")]
        if None not in lists:
            check_revoked(*lists, key, new)
    try:
        latest = json.loads(fetch(api + "/latest", "application/vnd.github+json"))["tag_name"]
        if not latest.startswith("installer-v"):
            warn(f"GitHub shows {latest} as the latest release; people looking for the installer land there (gh release edit TAG --latest=false)")
    except (OSError, ValueError):
        pass


def main():
    args, key, installed, web, where = sys.argv[1:], PROJECT_KEY, "0.1.0", False, []
    while args:
        a = args.pop(0)
        if a in ("--key", "--from") and args:
            if a == "--key":
                key = args.pop(0)
            else:
                installed = args.pop(0)
        elif a == "--online":
            web = True
        elif a.startswith("-"):
            sys.exit(__doc__)
        else:
            where.append(a)
    raw_key = base64.b64decode(key)
    if len(raw_key) != 32 or version(installed) is None or len(where) not in ((0, 1) if web else (2,)):
        sys.exit(__doc__)
    if web:
        online(where[0] if where else "summythq/anathema", raw_key, installed)
    else:
        read = lambda d, n: pathlib.Path(d, n).read_bytes()
        try:
            files = [read(where[0], n) for n in ("manifest.json", "manifest.json.sig", "Anathema.app.tar")]
            lists = [read(where[1], n) for n in ("revoked.json", "revoked.json.sig")]
        except OSError as e:
            sys.exit(f"{e}")
        new = check_release(*files, raw_key, installed)
        check_revoked(*lists, raw_key, new)
    if key != PROJECT_KEY:
        warn("checked with a key given by hand, NOT the project's: installed PCs would refuse this")
    if problems:
        print(f"\nNOT ACCEPTED: {len(problems)} check(s) failed")
        return 1
    who = "0.1.0 to 0.1.2" if installed == "0.1.0" else f"an installed app {installed}"
    print(f"\nthis would be accepted by {who}" + (", if they had that key" if key != PROJECT_KEY else ""))
    return 0


if __name__ == "__main__":
    sys.exit(main())
