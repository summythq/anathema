#!/usr/bin/env python3
"""Checks a kext's vtable against its parent class's vtable in the kernel or an Apple kext.

The kext headers come from an xnu release that need not match the kernel. If a parent class gained or lost a
virtual method, every slot after it shifts and calls land in the wrong method. This compares slot by slot: an
inherited slot must name the same function as the parent's slot, an overridden one is listed with what it
replaces, and a slot the parent keeps reserved is noted.

usage: vtcheck_parent.py KEXT_EXECUTABLE __ZTV<class> PARENT_BINARY __ZTV<parent>
       (PARENT_BINARY: the kernel or an Apple kext executable, fat or thin)
exit status 1 when an inherited slot differs.

Not the same as AnxWiFi80211/tools/vtcheck.py, which checks a compiled object against the spec's slot
table (TSV) before linking; this one reads the linked kext and the real parent binary.
"""
import struct
import sys

CPU_X86_64 = 0x01000007


def x86_64(data):
    if struct.unpack_from('>I', data)[0] == 0xcafebabe:
        for i in range(struct.unpack_from('>I', data, 4)[0]):
            ct, _, off, size, _ = struct.unpack_from('>IIIII', data, 8 + 20 * i)
            if ct == CPU_X86_64:
                return data[off:off + size]
        sys.exit('no x86_64 slice')
    return data


class Image:
    def __init__(self, path):
        d = self.d = x86_64(open(path, 'rb').read())
        if struct.unpack_from('<I', d)[0] != 0xfeedfacf:
            sys.exit(f'{path}: not a 64-bit Mach-O')
        self.segs, self.names, self.addr_of, self.relocs = [], {}, {}, {}
        self.kext = struct.unpack_from('<I', d, 12)[0] == 0xb
        ncmds, off = struct.unpack_from('<I', d, 16)[0], 32
        symtab = dysym = None
        for _ in range(ncmds):
            cmd, size = struct.unpack_from('<II', d, off)
            if cmd == 0x19:
                vm, vs, fo, fs = struct.unpack_from('<QQQQ', d, off + 24)
                self.segs.append((vm, fs, fo))
            elif cmd == 0x2:
                symtab = struct.unpack_from('<IIII', d, off + 8)
            elif cmd == 0xb:
                dysym = struct.unpack_from('<18I', d, off + 8)
            off += size
        syms = []
        symoff, nsyms, stroff, _ = symtab
        for i in range(nsyms):
            strx, ty, _, _, value = struct.unpack_from('<IBBHQ', d, symoff + 16 * i)
            name = d[stroff + strx:d.index(b'\0', stroff + strx)].decode()
            syms.append(name)
            if ty & 0xe0 == 0 and ty & 0x0e == 0x0e:
                self.addr_of.setdefault(name, value)
                if not name.startswith('__ZTV'):
                    self.names.setdefault(value, name)
        if dysym:
            extoff, nextrel, locoff, nlocrel = dysym[14:18]
            for i in range(nextrel):
                a, w = struct.unpack_from('<iI', d, extoff + 8 * i)
                self.relocs[a] = syms[w & 0xffffff]
            for i in range(nlocrel):
                a, _ = struct.unpack_from('<iI', d, locoff + 8 * i)
                self.relocs.setdefault(a, None)

    def q(self, va):
        for vm, fs, fo in self.segs:
            if vm <= va < vm + fs:
                return struct.unpack_from('<Q', self.d, fo + va - vm)[0]
        return None

    def slot(self, va):
        """(function name, defined here) for a vtable slot; None past the table's end."""
        if self.kext:
            if va not in self.relocs:
                return None  # an unlinked kext: every slot carries a relocation
            if self.relocs[va] is not None:
                return self.relocs[va], False
        v = self.q(va)
        if not v:
            return None
        return self.names.get(v, f'<{v:#x}>'), self.kext

    def vtable(self, sym):
        if sym not in self.addr_of:
            sys.exit(f'{sym} is not defined there')
        base, out = self.addr_of[sym] + 16, []
        while (n := self.slot(base + 8 * len(out))) is not None:
            out.append(n)
        return out


def main():
    if len(sys.argv) != 5:
        sys.exit(__doc__)
    mine = Image(sys.argv[1]).vtable(sys.argv[2])
    parent = Image(sys.argv[3]).vtable(sys.argv[4])
    bad = 0
    for i, (n, own) in enumerate(mine):
        p = parent[i][0] if i < len(parent) else None
        if n == p:
            continue
        if own:
            print(f'slot {i}: {n} overrides {p}')
        elif p and '_RESERVED' in p:
            print(f'slot {i}: note: the headers declare {n} where the kernel has the reserved {p}')
        else:
            print(f'slot {i}: MISMATCH inherits {n}, parent has {p}')
            bad += 1
    print(f'{len(mine)} slots, parent {len(parent)}: {"layout matches" if not bad else f"{bad} inherited slots differ"}')
    sys.exit(1 if bad else 0)


if __name__ == '__main__':
    main()
