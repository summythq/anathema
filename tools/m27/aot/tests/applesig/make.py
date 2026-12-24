#!/usr/bin/env python3
"""Makes the signed files that src/applesig.rs is tested with, by a certificate authority of its own (openssl; its keys are thrown away).
make.py OUTDIR -> system.bin (signed as Apple signs a program of the system), developer.bin (the same program by the intermediate for Developer ID),
root.sha256 (the fingerprint of this root). Nothing of Apple's is in them but the two names of its authorities."""
import hashlib, struct, subprocess, sys, tempfile
from pathlib import Path
out = Path(sys.argv[1]); t = Path(tempfile.mkdtemp())
run = lambda *a, **k: subprocess.run(["openssl", *map(str, a)], check=True, capture_output=True, **k).stdout
(t / "ca.ext").write_text("basicConstraints=critical,CA:true\n"); (t / "leaf.ext").write_text("extendedKeyUsage=codeSigning\n")
def cert(name, subject, by=None, ext="ca.ext"):
    run("req", "-new", "-newkey", "rsa:2048", "-nodes", "-keyout", t / f"{name}.key", "-out", t / f"{name}.csr", "-subj", subject, "-sha256")
    sign = ["-CA", t / f"{by}.pem", "-CAkey", t / f"{by}.key", "-CAcreateserial"] if by else ["-signkey", t / f"{name}.key"]
    run("x509", "-req", "-in", t / f"{name}.csr", *sign, "-days", 36500, "-sha256", "-extfile", t / ext, "-out", t / f"{name}.pem")
cert("root", "/C=US/O=Test/CN=Test Root")
cert("system", "/CN=Apple Code Signing Certification Authority/O=Apple Inc./C=US", "root")
cert("developer", "/CN=Developer ID Certification Authority/O=Apple Inc./C=US", "root")
(out / "root.sha256").write_bytes(hashlib.sha256(run("x509", "-in", t / "root.pem", "-outform", "DER")).digest())
be = lambda *v: struct.pack(f">{len(v)}I", *v)
blob = lambda magic, body: be(magic, 8 + len(body)) + body
IDENT = b"com.apple.test.program"
def program(by):
    cert(f"leaf-{by}", "/CN=Test Signing/O=Test/C=US", by, "leaf.ext")
    expr = be(6, 2, len(IDENT)) + IDENT + bytes(-len(IDENT) % 4) + be(3)
    req = blob(0xfade0c00, be(1) + expr); reqs = blob(0xfade0c01, be(1, 3, 20) + req)
    ents = blob(0xfade7171, b'<?xml version="1.0" encoding="UTF-8"?>\n<plist version="1.0"><dict><key>application-identifier</key><string>com.apple.test.program</string></dict></plist>\n')
    start, size = 5000, 6000
    code = (struct.pack("<8I", 0xfeedfacf, 0x100000c, 0x80000002, 2, 1, 16, 0, 0) + struct.pack("<4I", 0x1d, 16, start, size)).ljust(start, b"p")
    pages = [hashlib.sha256(code[i:i + 4096]).digest() for i in range(0, start, 4096)]
    special = {2: reqs, 5: ents}; slots = b"".join(hashlib.sha256(special[k]).digest() if k in special else bytes(32) for k in range(7, 0, -1))
    head = 44; hashes = head + len(IDENT) + 1 + len(slots)
    cd = blob(0xfade0c02, be(0x20001, 0, hashes, head, 7, len(pages), start) + bytes([32, 2, 27, 12]) + be(0) + IDENT + b"\0" + slots + b"".join(pages))
    (t / "cd").write_bytes(cd)
    cms = run("cms", "-sign", "-binary", "-in", t / "cd", "-signer", t / f"leaf-{by}.pem", "-inkey", t / f"leaf-{by}.key", "-certfile", t / "chain.pem", "-md", "sha256", "-nosmimecap", "-outform", "DER")
    parts = [(0, cd), (2, reqs), (5, ents), (0x10000, blob(0xfade0b01, cms))]; o = 12 + 8 * len(parts); index = b""; body = b""
    for k, b in parts: index += be(k, o + len(body)); body += b
    sb = blob(0xfade0cc0, be(len(parts)) + index + body); assert len(sb) <= size, len(sb)
    return code + sb.ljust(size, b"\0")
for by in ("system", "developer"):
    (t / "chain.pem").write_text((t / f"{by}.pem").read_text() + (t / "root.pem").read_text()); (out / f"{by}.bin").write_bytes(program(by))
subprocess.run(["rm", "-r", str(t)])
