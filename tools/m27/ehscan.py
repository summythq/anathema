#!/usr/bin/env python3
"""Check every personality pointer in the __eh_frame CIEs of an x86_64 dyld shared cache.

usage: ehscan.py CACHE [IMAGE-SUBSTRING]   (CACHE = the main file; its .01-.10 subcaches are read next to it)

A CIE with a 'P' augmentation names the personality routine libunwind calls in phase 1. ok = the value (read
through the slot for indirect encodings, unslid) points into a __TEXT mapping. Anything else is printed and the
exit status is 1. 27.3 26C5056a has exactly one bad CIE, libdispatch's (the _dispatch_client_callout* FDEs, see
cache273.md "libdispatch personality"); gen_cache.py's unwind273 patch fixes it, after which this prints 0 bad.
"""
import collections, mmap, os, struct, sys


def uleb(b, p):
    r = s = 0
    while True:
        c = b[p]; p += 1; r |= (c & 0x7f) << s; s += 7
        if c < 0x80:
            return r, p


def sleb(b, p):
    r = s = 0
    while True:
        c = b[p]; p += 1; r |= (c & 0x7f) << s; s += 7
        if c < 0x80:
            return (r - (1 << s) if c & 0x40 else r), p


def main(base, filt=None):
    files = [base] + [base + f'.{i:02d}' for i in range(1, 11) if os.path.exists(base + f'.{i:02d}')]
    maps, text = [], []  # (addr, size, mm, fileoff, value mask, value add), (addr, size) of each file's __TEXT
    for fn in files:
        with open(fn, 'rb') as f:
            m = mmap.mmap(f.fileno(), 0, access=mmap.ACCESS_READ)
        mwo, mwc = struct.unpack_from('<II', m, 0x138)  # mappingWithSlideOffset/Count
        for i in range(mwc):
            a, sz, fo, so, ss, _fl, _mp, _ip = struct.unpack_from('<QQQQQQII', m, mwo + i * 56)
            dm = va = None
            if ss:
                dm, va = struct.unpack_from('<QQ', m, so + 24)  # slide info v5: value_mask, value_add
            maps.append((a, sz, m, fo, dm, va))
            if i == 0:
                text.append((a, sz))

    def loc(a):
        for ma, sz, m, fo, dm, va in maps:
            if ma <= a < ma + sz:
                return m, fo + a - ma, dm, va

    def rd(a, n):
        l = loc(a)
        return None if l is None else l[0][l[1]:l[1] + n]

    def ptr(a):
        l = loc(a)
        if l is None:
            return None
        raw = struct.unpack_from('<Q', l[0], l[1])[0]
        return raw if l[2] is None or raw == 0 else (raw & ~l[2]) + l[3]

    m0 = maps[0][2]
    io, ic = struct.unpack_from('<II', m0, 0x1c0)  # imagesOffset/Count
    total, bad = 0, []
    for i in range(ic):
        addr, _mt, _ino, po, _pad = struct.unpack_from('<QQQII', m0, io + i * 32)
        path = m0[po:m0.find(b'\0', po)].decode()
        if filt and filt not in path:
            continue
        hdr = rd(addr, 32)
        if hdr is None:
            continue
        ncmds, sizeofcmds = struct.unpack_from('<II', hdr, 16)
        lc, p, eh = rd(addr + 32, sizeofcmds), 0, None
        for _ in range(ncmds):
            cmd, sz = struct.unpack_from('<II', lc, p)
            if cmd == 0x19:  # LC_SEGMENT_64
                for k in range(struct.unpack_from('<I', lc, p + 64)[0]):
                    s = lc[p + 72 + k * 80:p + 152 + k * 80]
                    if s[:16].rstrip(b'\0') == b'__eh_frame':
                        eh = struct.unpack_from('<QQ', s, 32)
            p += sz
        if not eh:
            continue
        ea, esz = eh
        b, p = rd(ea, esz), 0
        while p + 8 <= len(b):
            ln, cid = struct.unpack_from('<II', b, p)
            if ln == 0:
                break
            if cid == 0:  # CIE
                q = p + 9
                aug = b[q:b.find(b'\0', q)].decode()
                q += len(aug) + 1
                _, q = uleb(b, q); _, q = sleb(b, q); _, q = uleb(b, q)
                if aug.startswith('z') and 'P' in aug:
                    _, q = uleb(b, q)
                    for ch in aug[1:]:
                        if ch == 'P':
                            enc = b[q]; q += 1
                            assert enc & 0x0f == 0x0b, hex(enc)  # sdata4, the only one Apple's linker emits
                            v = struct.unpack_from('<i', b, q)[0]
                            slot = (ea + q if enc & 0x70 == 0x10 else 0) + v  # pcrel or absolute
                            q += 4
                            val = ptr(slot) if enc & 0x80 else slot  # indirect: the slot holds the pointer
                            total += 1
                            if val is None or not any(a <= val < a + n for a, n in text):
                                bad.append((path, hex(ea + p), hex(enc), v, hex(val or 0)))
                        elif ch in 'LR':
                            q += 1
                        else:
                            break
            p += 4 + ln
    print(f'{total} CIEs with a personality, {len(bad)} bad')
    for x in bad:
        print('  %s CIE %s enc %s value %d -> %s' % x)
    return 1 if bad else 0


if __name__ == '__main__':
    sys.exit(main(*sys.argv[1:3]))
