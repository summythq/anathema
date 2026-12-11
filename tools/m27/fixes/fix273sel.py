#!/usr/bin/env python3
"""fix273sel.py: ObjC selector helper for the Tahoe stand-ins that run against 27.3's frameworks.

  fix273sel.py scan  BIN UNIVERSE           list selectors BIN sends (its __objc_selrefs) that appear nowhere in UNIVERSE
                                            (UNIVERSE = one selector name per line, e.g. every string of the x86 cache).
                                            Such a send ends in "unrecognized selector" -> NSException -> crash.
  fix273sel.py nil   IN OUT SEL [SEL ...]   rewrite every `mov selref,%rsi ... call *objc_msgSend` that sends one of the
                                            selectors into `xor %eax,%eax; nop` (same effect as messaging nil), so the
                                            send is skipped. Run on the thin x86_64 slice; re-sign afterwards:
                                            codesign -f -s - --preserve-metadata=identifier,entitlements,requirements,flags OUT
"""
import struct, sys

def parse(d):
    magic, = struct.unpack_from('<I', d, 0)
    assert magic == 0xfeedfacf, 'thin 64-bit Mach-O expected'
    ncmds, = struct.unpack_from('<I', d, 16)
    off = 32; segs = []; secs = {}; cf = None
    for _ in range(ncmds):
        cmd, sz = struct.unpack_from('<II', d, off)
        if cmd == 0x19:
            name = d[off + 8:off + 24].rstrip(b'\0').decode()
            vmaddr, vmsize, fileoff, filesize = struct.unpack_from('<QQQQ', d, off + 24)
            nsects, = struct.unpack_from('<I', d, off + 64)
            segs.append((name, vmaddr, vmsize, fileoff, filesize))
            s = off + 72
            for _ in range(nsects):
                sn = d[s:s + 16].rstrip(b'\0').decode(); sg = d[s + 16:s + 32].rstrip(b'\0').decode()
                addr, size, foff = struct.unpack_from('<QQI', d, s + 32)
                secs[(sg, sn)] = (addr, size, foff); s += 80
        elif cmd == 0x80000034:
            cf = struct.unpack_from('<II', d, off + 8)
        off += sz
    return segs, secs, cf

def va2off(segs, va):
    for n, vm, vs, fo, fs in segs:
        if vm <= va < vm + vs and va - vm < fs: return fo + va - vm
    return None

def cstr(d, o):
    return d[o:d.index(b'\0', o)].decode('utf-8', 'replace')

def binds(d, segs, cf):
    """{slot vmaddr: import symbol name} from the chained fixups (pointer formats 2 and 6, DYLD_CHAINED_IMPORT)"""
    dataoff, _size = cf
    _v, starts_off, imp_off, sym_off, imp_count, imp_fmt, _sf = struct.unpack_from('<7I', d, dataoff)
    assert imp_fmt == 1
    names = []
    for i in range(imp_count):
        v, = struct.unpack_from('<I', d, dataoff + imp_off + 4 * i)
        names.append(cstr(d, dataoff + sym_off + (v >> 9)))
    seg_count, = struct.unpack_from('<I', d, dataoff + starts_off)
    out = {}
    for si in range(seg_count):
        so, = struct.unpack_from('<I', d, dataoff + starts_off + 4 + 4 * si)
        if not so: continue
        base = dataoff + starts_off + so
        _sz, _ps, pfmt, segoff, _mp, pcount = struct.unpack_from('<IHHQIH', d, base)
        assert pfmt in (2, 6), 'pointer format %d' % pfmt
        _n, seg_vm, _vs, seg_fo, _fs = segs[si]
        for pi in range(pcount):
            st, = struct.unpack_from('<H', d, base + 22 + 2 * pi)
            if st == 0xffff: continue
            pg = pi * 0x1000 + st
            while True:
                v, = struct.unpack_from('<Q', d, seg_fo + pg)
                if v >> 63:
                    out[seg_vm + pg] = names[v & 0xffffff]
                nxt = (v >> 51) & 0xfff
                if not nxt: break
                pg += nxt * 4
    return out

def selrefs(d, segs, secs):
    """{selector name: [selref slot vmaddr]}"""
    for k in (('__DATA', '__objc_selrefs'), ('__DATA_CONST', '__objc_selrefs')):
        if k in secs: addr, size, foff = secs[k]; break
    else: return {}
    res = {}
    for i in range(size // 8):
        v, = struct.unpack_from('<Q', d, foff + 8 * i)
        so = va2off(segs, 0x100000000 + (v & 0xfffffffff))
        if so is None: continue
        res.setdefault(cstr(d, so), []).append(addr + 8 * i)
    return res

def cmd_scan(binp, univ):
    d = open(binp, 'rb').read(); segs, secs, cf = parse(d)
    u = set(l.rstrip('\n') for l in open(univ, errors='replace'))
    miss = sorted(s for s in selrefs(d, segs, secs) if s not in u)
    for s in miss: print(s)
    print('%d selectors not found in %s' % (len(miss), univ), file=sys.stderr)

def cmd_nil(inp, outp, sels):
    d = bytearray(open(inp, 'rb').read()); segs, secs, cf = parse(d)
    refs = selrefs(d, segs, secs); bd = binds(d, segs, cf)
    taddr, tsize, toff = secs[('__TEXT', '__text')]
    want = {}
    for s in sels:
        if s not in refs: print('skip (selector not referenced):', s); continue
        for slot in refs[s]: want[slot] = s
    n = 0
    p = toff
    end = toff + tsize
    while p < end - 7:
        if d[p:p + 3] == b'\x48\x8b\x35':                       # movq disp32(%rip), %rsi
            disp, = struct.unpack_from('<i', d, p + 3)
            slot = taddr + (p - toff) + 7 + disp
            if slot in want:
                q = p + 7; ok = False
                while q < min(end - 6, p + 7 + 40):
                    if d[q:q + 2] == b'\xff\x15':
                        cd, = struct.unpack_from('<i', d, q + 2)
                        cslot = taddr + (q - toff) + 6 + cd
                        if bd.get(cslot) == '_objc_msgSend':
                            d[q:q + 6] = b'\x31\xc0\x0f\x1f\x40\x00'   # xorl %eax,%eax ; nopl 0(%rax)
                            print('nil-send %s at %#x' % (want[slot], taddr + (q - toff))); n += 1; ok = True
                        break
                    if d[q] in (0xe8, 0xe9): break
                    q += 1
                if not ok: print('WARNING: no objc_msgSend call found after selref load at %#x (%s)' % (taddr + (p - toff), want[slot]))
        p += 1
    print('patched %d send(s)' % n)
    open(outp, 'wb').write(d)

if __name__ == '__main__':
    if len(sys.argv) >= 4 and sys.argv[1] == 'scan': cmd_scan(sys.argv[2], sys.argv[3])
    elif len(sys.argv) >= 5 and sys.argv[1] == 'nil': cmd_nil(sys.argv[2], sys.argv[3], sys.argv[4:])
    else: print(__doc__); sys.exit(2)
