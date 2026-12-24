#!/usr/bin/env python3
"""Build cpuname.bin from cpuname.c: the bytes that replace AppleSystemInfo's CopyCPUKind in the x86_64 cache.

usage: cpuname.py          (needs clang; rewrites cpuname.bin and prints where its two imports are called)

Calls inside the code are resolved here. The two imports keep a zero target: they depend on the cache the bytes go
into (CALLS, filled in by link()).
"""
import os, struct, subprocess, tempfile

HERE = os.path.dirname(os.path.abspath(__file__))
# offset of the rel32 of each imported call in cpuname.bin
CALLS = {'_sysctlbyname': 0x65, '_CFStringCreateWithCString': 0x1c7}
FLAGS = ('-target x86_64-apple-macos13 -Oz -ffreestanding -fno-builtin -fno-stack-protector -fno-jump-tables '
         '-fno-asynchronous-unwind-tables -fno-unwind-tables -mno-sse -mno-mmx -mno-red-zone -fomit-frame-pointer').split()


def blob():
    with open(os.path.join(HERE, 'cpuname.bin'), 'rb') as f:
        return f.read()


def link(code, at, targets):
    """code placed at address `at`, its imports calling targets[name]."""
    out = bytearray(code)
    for name, off in CALLS.items():
        struct.pack_into('<i', out, off, targets[name] - (at + off + 4))
    return bytes(out)


def build():
    """(code, {import: offset}) from cpuname.c. Fails on anything that could not be copied as is."""
    with tempfile.TemporaryDirectory() as tmp:
        obj = os.path.join(tmp, 'cpuname.o')
        subprocess.run(['clang', *FLAGS, '-c', os.path.join(HERE, 'cpuname.c'), '-o', obj], check=True)
        d = open(obj, 'rb').read()
    ncmds = struct.unpack_from('<I', d, 16)[0]
    p, sections, symtab = 32, [], None
    for _ in range(ncmds):
        cmd, size = struct.unpack_from('<II', d, p)
        if cmd == 0x19:
            for i in range(struct.unpack_from('<I', d, p + 64)[0]):
                s = d[p + 72 + 80 * i:p + 152 + 80 * i]
                sections.append((s[:16].rstrip(b'\0'),) + struct.unpack_from('<QQIIII', s, 32))
        elif cmd == 2:
            symtab = struct.unpack_from('<IIII', d, p + 8)
        p += size
    if [s[0] for s in sections] != [b'__text']:
        raise SystemExit(f'cpuname.c has more than code: {[s[0] for s in sections]}')
    _name, _addr, size, off, _align, reloff, nreloc = sections[0]
    code = bytearray(d[off:off + size])
    symoff, nsyms, stroff, _ = symtab
    syms = []
    for i in range(nsyms):
        strx, ntype, sect, _desc, value = struct.unpack_from('<IBBHQ', d, symoff + 16 * i)
        syms.append((d[stroff + strx:d.index(b'\0', stroff + strx)].decode(), sect, value))
    if [v for n, _s, v in syms if n == '_anathema_cpu_kind'] != [0]:
        raise SystemExit('anathema_cpu_kind is not first')
    calls = {}
    for i in range(nreloc):
        at, info = struct.unpack_from('<iI', d, reloff + 8 * i)
        num, kind, extern = info & 0xffffff, info >> 28, info >> 27 & 1
        if kind != 2 or not extern:  # X86_64_RELOC_BRANCH
            raise SystemExit(f'unexpected relocation at {at:#x}')
        name, sect, value = syms[num]
        if sect:
            struct.pack_into('<i', code, at, value - (at + 4))
        elif name in calls:
            raise SystemExit(f'{name} is called twice')
        else:
            calls[name] = at
    return bytes(code), calls


if __name__ == '__main__':
    code, calls = build()
    open(os.path.join(HERE, 'cpuname.bin'), 'wb').write(code)
    print(len(code), 'bytes, imports at', {k: hex(v) for k, v in calls.items()})
    if calls != CALLS:
        raise SystemExit('update CALLS here and CPUNAME_CALLS in payload.rs')
