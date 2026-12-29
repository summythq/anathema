#!/usr/bin/env python3
"""python3 tools/release/test_check_app_update.py: a release made here with a throw-away key is accepted, and each fault is found."""
import base64, contextlib, hashlib, importlib.util, io, json, os, plistlib, struct, sys, tarfile, tempfile, unittest

spec = importlib.util.spec_from_file_location("check_app_update", os.path.join(os.path.dirname(os.path.abspath(__file__)), "check-app-update.py"))
c = importlib.util.module_from_spec(spec)
spec.loader.exec_module(c)

SEED = hashlib.sha512(b"a key for this test only").digest()
SECRET = (int.from_bytes(SEED[:32], "little") & ((1 << 254) - 8)) | (1 << 254)


def packed(p):
    z = pow(p[2], c.P - 2, c.P)
    x, y = p[0] * z % c.P, p[1] * z % c.P
    return (y | (x & 1) << 255).to_bytes(32, "little")


KEY = packed(c.times(SECRET, c.BASE))


def sign(message):
    r = int.from_bytes(hashlib.sha512(SEED[32:] + message).digest(), "little") % c.L
    big_r = packed(c.times(r, c.BASE))
    k = int.from_bytes(hashlib.sha512(big_r + KEY + message).digest(), "little") % c.L
    return base64.b64encode(big_r + ((r + k * SECRET) % c.L).to_bytes(32, "little")) + b"\n"


def program(cpu=0x01000007, minos=(27, 0), key=KEY):
    """A Mach-O with nothing but the public key in it, signed ad hoc."""
    body = base64.b64encode(key).ljust(5000, b"\0")
    commands = struct.pack("<IIIIII", 0x32, 24, 1, minos[0] << 16 | minos[1] << 8, 0, 0)
    end = 32 + len(commands) + 16 + len(body)
    head = struct.pack("<IIIIIIII", 0xfeedfacf, cpu, 3, 2, 2, len(commands) + 16, 0, 0)
    pages = (end + 4095) // 4096
    size = 12 + 8 + 44 + 32 * pages
    code = head + commands + struct.pack("<IIII", 0x1d, 16, end, size) + body
    hashes = b"".join(hashlib.sha256(code[i * 4096:(i + 1) * 4096]).digest() for i in range(pages))
    cd = struct.pack(">IIIIIIIIIBBBBI", 0xfade0c02, 44 + len(hashes), 0x20100, 2, 44, 0, 0, pages, end, 32, 2, 0, 12, 0) + hashes
    return code + struct.pack(">IIIII", 0xfade0cc0, size, 1, 0, 20) + cd


def release(new="0.1.3", drop=(), extra=(), info={}, exe=None, **manifest):
    exe = program() if exe is None else exe
    plist = {"CFBundleIdentifier": "net.summyt.anathema", "CFBundleShortVersionString": new, "CFBundleExecutable": "Anathema",
             "LSMinimumSystemVersion": "27.0", **info}
    files = {"Info.plist": plistlib.dumps(plist), "MacOS/Anathema": exe, "MacOS/anathema-update-helper": exe, "MacOS/anathema-flash": exe}
    files.update({f"Resources/{n}": b"x" for n in ("compat.json", "EBGaramond.ttf", "EBGaramond-Greek.ttf", "MartianMono.ttf", "Piazzolla-Regular.ttf", "Piazzolla-SemiBold.ttf", "PixelifySans-600.ttf")})
    out = io.BytesIO()
    with tarfile.open(fileobj=out, mode="w", format=tarfile.USTAR_FORMAT) as t:
        for n, b in files.items():
            if n in drop:
                continue
            i = tarfile.TarInfo(f"Anathema.app/Contents/{n}")
            i.size, i.mode = len(b), 0o755 if "MacOS" in n else 0o644
            t.addfile(i, io.BytesIO(b))
        for name, link in extra:
            i = tarfile.TarInfo(name)
            i.type, i.linkname = tarfile.SYMTYPE, link
            t.addfile(i)
    tar = out.getvalue()
    m = {"format": 1, "kind": "app", "version": new, "files": [{"name": "Anathema.app.tar", "target": "app:Anathema.app", "component": "app",
         "sha256": hashlib.sha256(tar).hexdigest(), "size": len(tar)}], **manifest}
    raw = json.dumps(m).encode()
    return raw, sign(raw), tar


def revoked(app=(), serial=1):
    raw = json.dumps({"format": 1, "kind": "revoked", "serial": serial, "revoked": {"system": [], "app": list(app), "drivers": []}}).encode()
    return raw, sign(raw)


class Check(unittest.TestCase):
    def run_it(self, files, lists, installed="0.1.0"):
        with tempfile.TemporaryDirectory() as d:
            for n, b in zip(("manifest.json", "manifest.json.sig", "Anathema.app.tar", "revoked.json", "revoked.json.sig"), (*files, *lists)):
                with open(os.path.join(d, n), "wb") as f:
                    f.write(b)
            c.problems.clear()
            c.warnings.clear()
            argv, sys.argv = sys.argv, ["x", "--key", base64.b64encode(KEY).decode(), "--from", installed, d, d]
            out = io.StringIO()
            try:
                with contextlib.redirect_stdout(out):
                    code = c.main()
            finally:
                sys.argv = argv
            return code, list(c.problems), out.getvalue()

    def refused(self, words, files=None, lists=None, **k):
        code, problems, out = self.run_it(files or release(), lists or revoked(), **k)
        self.assertEqual(code, 1, out)
        self.assertTrue(any(words in p for p in problems), f"{words!r} not in {problems}")
        self.assertNotIn("would be accepted", out)

    def test_known_signature(self):
        # RFC 8032, 7.1, test 2
        key = bytes.fromhex("3d4017c3e843895a92b70aa74d1b7ebc9c982ccf2ec4968cc0cd55f12af4660c")
        sig = bytes.fromhex("92a009a9f0d4cab8720e820b5f642540a2b27b5416503f8fb3762223ebdb69da085ac1e43e15996e458f3613d0f11d8c387b2eaeb4302aeeb00d291612bb0c00")
        self.assertTrue(c.signature_ok(b"\x72", base64.b64encode(sig), key))
        self.assertFalse(c.signature_ok(b"\x73", base64.b64encode(sig), key))

    def test_a_good_release(self):
        code, problems, out = self.run_it(release(), revoked())
        self.assertEqual((code, problems), (0, []), out)
        self.assertIn("this would be accepted by 0.1.0 to 0.1.2", out)
        self.assertEqual(self.run_it(release(extra=[("Anathema.app/Contents/x", "MacOS/Anathema")]), revoked(["0.1.4"]))[0], 0)

    def test_each_fault(self):
        raw, sig, tar = release()
        self.refused("signed with", (raw + b" ", sig, tar))
        self.refused("sha256", (raw, sig, tar[:-1] + b"x"))
        self.refused("size", (raw, sig, tar + b"\0"))
        self.refused("newer than", release("0.1.0"))
        self.refused("newer than", release("0.1.3"), installed="0.1.3")
        self.refused("version like", release("0.1.03"))
        self.refused("min_from", release(min_from="0.1.2"))
        self.refused("kind app", release(kind="drivers"))
        self.refused("calls itself", release(info={"CFBundleShortVersionString": "0.1.2"}))
        self.refused("may open it", release(info={"LSMinimumSystemVersion": "27.4"}))
        self.refused("anathema-update-helper is there", release(drop=["MacOS/anathema-update-helper"]))
        self.refused("EBGaramond", release(drop=["Resources/EBGaramond.ttf"]))
        self.refused("leads outside", release(extra=[("Anathema.app/Contents/x", "../../etc")]))
        self.refused("only files", release(extra=[("Other.app", "x")]))
        self.refused("translated to x86_64", release(exe=program(cpu=0x0100000c)))
        self.refused("runs on macOS", release(exe=program(minos=(28, 0))))
        self.refused("public key", release(exe=program(key=bytes(32))))
        damaged = bytearray(program())
        damaged[300] ^= 1
        self.refused("not changed afterwards", release(exe=bytes(damaged)))

    def test_the_list_of_withdrawn_updates(self):
        self.refused("not withdrawn", lists=revoked(["0.1.3"]))
        self.refused("serial", lists=revoked(serial=0))
        self.refused("lists for", lists=revoked(["0.1"]))
        self.refused("signed with", lists=(revoked()[0], revoked(serial=2)[1]))

    def ask_github(self, published=True, prerelease=False, tag="app-v0.1.3", latest="installer-v0.1.2"):
        """--online against a pretended GitHub. A draft is not served to anybody who isn't signed in."""
        base, api = "https://github.com/o/r/releases/download", "https://api.github.com/repos/o/r/releases"
        files = {f"{base}/{tag}/{n}": b for n, b in zip(("manifest.json", "manifest.json.sig", "Anathema.app.tar"), release())}
        files.update({f"{base}/revoked/{n}": b for n, b in zip(("revoked.json", "revoked.json.sig"), revoked())})

        def rel(t):
            return {"tag_name": t, "draft": False, "prerelease": prerelease and t == tag,
                    "assets": [{"name": u.rsplit("/", 1)[1], "browser_download_url": u} for u in files if f"/{t}/" in u]}
        pages = {api + "?per_page=100": [rel("installer-v0.1.2"), rel(tag)], api + "/latest": rel(latest)}
        if published:
            pages[api + "/tags/revoked"] = rel("revoked")

        def fetch(url, accept=""):
            if url in pages:
                return json.dumps(pages[url]).encode()
            if url in files:
                return files[url]
            raise c.urllib.error.HTTPError(url, 404, "Not Found", None, None)
        c.problems.clear()
        c.warnings.clear()
        real, c.fetch = c.fetch, fetch
        try:
            with contextlib.redirect_stdout(io.StringIO()):
                c.online("o/r", KEY, "0.1.0")
        finally:
            c.fetch = real
        return list(c.problems), list(c.warnings)

    def test_what_github_serves(self):
        self.assertEqual(self.ask_github(), ([], []))
        self.assertIn("the release `revoked` is published", self.ask_github(published=False)[0])
        self.assertIn("a published app-vX.Y.Z", self.ask_github(prerelease=True)[0][0])
        self.assertIn("tagged app-v0.1.3", self.ask_github(tag="app-v0.1.4")[0][0])
        self.assertIn("as the latest release", self.ask_github(latest="app-v0.1.3")[1][0])


if __name__ == "__main__":
    unittest.main()
