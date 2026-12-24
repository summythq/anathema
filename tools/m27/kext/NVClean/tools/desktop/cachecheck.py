#!/usr/bin/env python3
"""cachecheck.py [CC]: tests cachefix.c on made-up files, which have the form of macOS's shared cache (26C5056a and 26C62) and nothing of its content.
"make" must change exactly the known bytes and "back" give the first file again; everything that is not exactly as expected must be refused, with nothing left behind."""
import hashlib, os, struct, subprocess, sys, tempfile

HERE = os.path.dirname(os.path.abspath(__file__))
PAGES = 31278
SIG = PAGES * 4096
# name, UUID, the two places: offset, bytes before, as installed, changed, bytes after
BUILDS = [('26C5056a', '5110770362ba38cd88a069b985b64f5a', [(127250272, '14efffff00000000', '31c0c3', '803d16', 'e0e03b01755148833df7'), (128108660, '4883f8ff0f94c0b9', '01', '02', '00000041bf08000000440f44f9')]),
          ('26C62', '2faf0e8b21093e8da587e0885e369d8f', [(127225696, '14efffff00000000', '31c0c3', '803d16', '40e13b01755148833df7'), (128084084, '4883f8ff0f94c0b9', '01', '02', '00000041bf08000000440f44f9')])]
NAME, UUID, SITES = BUILDS[0]

def signature(f):
    f.seek(0); empty = hashlib.sha256(bytes(4096)).digest(); h = []
    for _ in range(PAGES):
        b = f.read(4096); h.append(empty if b == bytes(4096) else hashlib.sha256(b).digest())
    cd = struct.pack('>9I4BI', 0xfade0c02, 44 + 32 * PAGES, 0x20400, 2, 44, 0, 0, PAGES, SIG, 32, 2, 0, 12, 0) + b''.join(h)
    s = struct.pack('>5I', 0xfade0cc0, 20 + len(cd), 1, 0, 20) + cd
    return s + bytes(-len(s) % 4096)

def made(path, card=(), sign=True):
    with open(path, 'w+b') as f:
        f.truncate(SIG)
        f.seek(0); f.write(b'dyld_v1  x86_64\0')
        f.seek(0x58); f.write(bytes.fromhex(UUID))
        f.seek(1 << 20); f.write(os.urandom(9000))
        for i, (at, b, soft, new, a) in enumerate(SITES):
            f.seek(at - len(b) // 2); f.write(bytes.fromhex(b + (new if i in card else soft) + a))
        n = 20 + 44 + 32 * PAGES; n += -n % 4096
        f.seek(0x28); f.write(struct.pack('<2Q', SIG, n))
        s = signature(f); f.seek(SIG); f.write(s)

def main(build):
    global NAME, UUID, SITES
    NAME, UUID, SITES = build; other = next(b for b in BUILDS if b[0] != NAME); bad = 0; print('--', NAME)
    with tempfile.TemporaryDirectory() as t:
        exe, a, b, c = (os.path.join(t, x) for x in ('cachefix', 'a', 'b', 'c'))
        subprocess.run([sys.argv[1] if len(sys.argv) > 1 else 'cc', '-O2', '-Wall', '-Wextra', '-Werror', '-o', exe, os.path.join(HERE, 'cachefix.c')], check=True)
        run = lambda *x: subprocess.run([exe, *x], capture_output=True, text=True)
        def say(ok, what):
            nonlocal bad
            bad += not ok; print('ok  ' if ok else 'FAIL', what)
        data = lambda p: open(p, 'rb').read()
        made(a); d = data(a); os.chmod(a, 0o755)
        r = run('state', a); say(r.stdout.split() == ['software', hashlib.sha256(d).hexdigest()], 'the file as installed is known, and its SHA-256 right')
        say(run('build', a).stdout.strip() == NAME, 'its macOS is known by the UUID')
        r = run('make', a, b); e = data(b); off = [i for i in range(0, len(d), 4096) if d[i:i + 4096] != e[i:i + 4096]]
        want = bytearray(d)
        for at, _, _, new, _ in SITES: want[at:at + len(new) // 2] = bytes.fromhex(new)
        for at, *_ in SITES: p = at // 4096; want[SIG + 64 + 32 * p:SIG + 96 + 32 * p] = hashlib.sha256(want[p * 4096:p * 4096 + 4096]).digest()
        say(r.returncode == 0 and e == bytes(want), f'make changes the two places and their two checksums, nothing else ({len(off)} pages of the file differ)')
        say(os.stat(b).st_mode & 0o777 == 0o755, 'and keeps the mode')
        say(run('state', b).stdout.startswith('card '), 'the new file is known')
        say(run('back', b, c).returncode == 0 and data(c) == d, 'back gives the first file, byte for byte'); os.unlink(c)
        def refused(what, *cmd):
            r = run(*cmd, c); say(r.returncode == 1 and not os.path.exists(c), f'refused: {what} ({r.stderr.strip().split(": ", 1)[-1].split(": /")[0]})')
        refused('make on a changed file', 'make', b); refused('back on the first file', 'back', a)
        r = run('make', a, b); say(r.returncode == 1 and data(b) == e, 'refused: a target that exists, which stays as it is')
        made(b, card=(0,)); refused('only the first change', 'make', b); refused('only the first change, back', 'back', b)
        made(b, card=(1,)); refused('only the second change', 'make', b)
        def hurt(what, at, new, cut=None):
            with open(b, 'wb') as f: f.write(d)
            with open(b, 'r+b') as f:
                if cut is not None: f.truncate(cut)
                else: f.seek(at); f.write(new)
            refused(what, 'make', b)
        hurt('another macOS (UUID)', 0x58, b'\x52'); hurt('this file with the UUID of ' + other[0], 0x58, bytes.fromhex(other[1])); say(run('build', b).returncode == 1, 'and build does not take it for ' + other[0]); hurt('another processor', 9, b'arm64e\0'); hurt('one bit wrong far away', (1 << 20) + 77, bytes([d[(1 << 20) + 77] ^ 1]))
        hurt('other code before the first place', SITES[0][0] - 1, b'\x90'); hurt('other code after the second place', SITES[1][0] + 5, b'\x90'); hurt('other bytes at the first place', SITES[0][0], b'\x90')
        hurt('a wrong checksum in the signature', SIG + 64 + 32 * 5, b'\xff'); hurt('a signature cut off', 0, b'', len(d) - 1); hurt('a file cut off', 0, b'', 5000); hurt('an empty file', 0, b'', 0)
        hurt('a signature with 16 KiB pages', SIG + 20 + 39, b'\x0e'); hurt('a signature that covers less', SIG + 20 + 32, struct.pack('>I', SIG - 4096)); hurt('more parts in the signature than it can have', SIG + 8, struct.pack('>I', 99))
        os.unlink(b); os.symlink('/dev/zero', b); refused('no file at all', 'make', b)
    return bad

bad = sum(main(b) for b in BUILDS)
print('cachecheck:', 'ok' if not bad else f'{bad} FAILED'); sys.exit(bad != 0)
