#!/usr/bin/env python3
"""Proof that a test never runs the developer's own x86 code: every Mach-O in the bundle must be thin x86_64 that
m27aot wrote (its sha256 is one recorded at translation), and none may equal an x86 slice of the original download.

usage: verify.py LAB TOKEN                 host side, on LAB/apps/TOKEN/test/X.app -> LAB/out/TOKEN/verify-host.json

runapp.py does the same in the guest after install (guest/at.sh machos lists every file with Mach-O magic and
its sha256) -> run*/verify-guest.json. Every regular file is looked at by its first bytes, whatever its name or
place (frameworks, XPC services, helpers, plug-ins, login items, nested apps, .dylib/.so/.bundle, resources).

Per file: ok (m27aot output), arm64-left (an arm64 file m27aot did not translate: it cannot run on x86_64; noted,
does not invalidate), or FAIL (x86 code that is not m27aot's: a fat file with an x86 slice, thin x86_64/i386 whose
hash was not recorded, or any file equal to an x86 slice of the original). One FAIL makes the app an invalid test.
"""
import hashlib, json, os, struct, sys

CPU = {0x01000007: "x86_64", 7: "i386", 0x0100000C: "arm64", 12: "arm"}
X86 = ("x86_64", "i386")


def macho_kind(head):
    """(kind, archs) from a file's first bytes; kind None when it is not a Mach-O or fat file"""
    if len(head) < 8:
        return None, []
    be, le = struct.unpack(">I", head[:4])[0], struct.unpack("<I", head[:4])[0]
    if be in (0xCAFEBABE, 0xCAFEBABF):
        n = struct.unpack(">I", head[4:8])[0]
        if not 0 < n <= 30:  # a Java class file shares the magic
            return None, []
        w, archs = (32 if be == 0xCAFEBABF else 20), []
        for i in range(n):
            o = 8 + i * w
            if o + 4 <= len(head):
                archs.append(CPU.get(struct.unpack(">I", head[o:o + 4])[0], "other"))
        return "fat", archs
    if le in (0xFEEDFACF, 0xFEEDFACE):
        return ("thin64" if le == 0xFEEDFACF else "thin32"), [CPU.get(struct.unpack("<I", head[4:8])[0], "other")]
    if be in (0xFEEDFACF, 0xFEEDFACE):  # big-endian Mach-O: not something macOS on x86 runs, still listed
        return "thin-be", ["other"]
    return None, []


def sha(b):
    return hashlib.sha256(b).hexdigest()


def x86_slices(app):
    """sha256 of every x86 slice (and every thin x86 file) in the app as downloaded"""
    out = set()
    for d, _, files in os.walk(app):
        for f in files:
            p = os.path.join(d, f)
            if os.path.islink(p) or not os.path.isfile(p):
                continue
            with open(p, "rb") as fh:
                head = fh.read(4096)
            kind, archs = macho_kind(head)
            if not kind or not any(a in X86 for a in archs):
                continue
            data = open(p, "rb").read()
            if kind == "fat":
                be = struct.unpack(">I", data[:4])[0]
                n, w = struct.unpack(">I", data[4:8])[0], (32 if be == 0xCAFEBABF else 20)
                for i in range(n):
                    o = 8 + i * w
                    ct = struct.unpack(">I", data[o:o + 4])[0]
                    if be == 0xCAFEBABF:
                        off, size = struct.unpack(">QQ", data[o + 8:o + 24])
                    else:
                        off, size = struct.unpack(">II", data[o + 8:o + 16])
                    if CPU.get(ct) in X86:
                        out.add(sha(data[off:off + size]))
            out.add(sha(data))
    return out


def judge(files, expected, orig_x86):
    """files: [{path, kind, archs, sha256}]; expected: {sha256}; -> (valid, per-file proof)"""
    proof, valid = [], True
    for f in files:
        archs, h = f["archs"], f["sha256"]
        if h in orig_x86:
            v = "FAIL: same bytes as an x86 slice of the original download"
        elif f["kind"] == "thin64" and archs == ["x86_64"] and h in expected:
            v = "ok: m27aot output (sha256 recorded at translation)"
        elif any(a in X86 for a in archs):
            v = "FAIL: x86 code that m27aot did not write"
        elif f["kind"] in ("thin64", "fat") and all(a == "arm64" for a in archs):
            v = "arm64-left: not translated, cannot run on x86_64"
        else:
            v = f"FAIL: unexpected Mach-O ({f['kind']} {archs})"
        valid &= not v.startswith("FAIL")
        proof.append(dict(f, verdict=v))
    return valid, proof


def scan(app):
    out = []
    for d, _, fs in os.walk(app):
        for f in fs:
            p = os.path.join(d, f)
            if os.path.islink(p) or not os.path.isfile(p):
                continue
            with open(p, "rb") as fh:
                head = fh.read(4096)
            kind, archs = macho_kind(head)
            if kind:
                out.append({"path": os.path.relpath(p, app), "kind": kind, "archs": archs,
                            "sha256": sha(open(p, "rb").read())})
    return sorted(out, key=lambda x: x["path"])


def expected_host(lab, token):
    tr = json.load(open(os.path.join(lab, "out", token, "translate.json")))
    return {f["out_sha256"] for f in tr["files"] if f.get("out_sha256")}


def parse_guest_list(txt):
    """at.sh machos lines: path \\t first-8-bytes-hex \\t cputype-or-nfat-hex... \\t sha256 -> files"""
    out = []
    for l in txt.splitlines():
        p = l.split("\t")
        if len(p) != 3 or len(p[2]) != 64:
            continue
        head = bytes.fromhex(p[1])
        kind, archs = macho_kind(head)
        if kind:
            out.append({"path": p[0], "kind": kind, "archs": archs, "sha256": p[2]})
    return out


def main(lab, token):
    meta = json.load(open(os.path.join(lab, "out", token, "meta.json")))
    orig = x86_slices(os.path.join(lab, "apps", token, "orig", meta["app"]))
    json.dump(sorted(orig), open(os.path.join(lab, "out", token, "orig-x86.json"), "w"))
    valid, proof = judge(scan(os.path.join(lab, "apps", token, "test", meta["app"])), expected_host(lab, token), orig)
    json.dump({"valid": valid, "files": proof, "orig_x86_slices": len(orig)},
              open(os.path.join(lab, "out", token, "verify-host.json"), "w"), indent=1)
    bad = [p for p in proof if p["verdict"].startswith("FAIL")]
    print(f"{token}: verify host: {'ok' if valid else 'INVALID'} ({len(proof)} Mach-O, {len(bad)} failing, "
          f"{sum(p['verdict'].startswith('arm64-left') for p in proof)} arm64 left)")
    for p in bad:
        print(f"  {p['path']}: {p['verdict']}")
    return 0 if valid else 1


if __name__ == "__main__":
    if len(sys.argv) < 3:
        print(__doc__, file=sys.stderr); sys.exit(2)
    sys.exit(main(sys.argv[1], sys.argv[2]))
