#!/usr/bin/env python3
"""Map kernel addresses from one macOS 27 x86_64 kernel build to another, by symbol and offset.

usage: kmap.py OLD_KERNEL NEW_KERNEL ADDR [ADDR ...] [--bytes N]

OLD_KERNEL / NEW_KERNEL are the unstripped KDK kernels (System/Library/Kernels/kernel). ADDR is a kernel VA
(0xffffff80003e58a5) or a loader PA (0x3e58a5, anything below 0x100000000). For each address it prints the
symbol it sits in and its offset, and the address at the same offset inside the same symbol of the new kernel.
With --bytes N it also prints the N bytes at both addresses and whether they are equal (they will differ where
an instruction holds a rip-relative or call displacement).

Read the verdict column before you trust a mapping:
  ok        the new address is still inside the same symbol
  OTHER     it landed in a different symbol: the function changed size, or the address is in a static function that
            has no symbol of its own, so the old symbol name only names the closest one before it. Find the spot by
            hand (disassemble both, `otool -tV`) instead.
  DATA?     the address is in a data segment at a non-zero offset into its symbol: data layouts shift between
            builds, so anchor it on an instruction that references it, or use a symbol that starts exactly there.
Used for the 27.2.1 (26B131) -> 27.3 (26C5056a) loader port, see HANDOFF.md.
"""
import bisect, struct, sys

KBASE = 0xFFFFFF8000000000


class Kernel:
    def __init__(self, path):
        d = self.d = open(path, "rb").read()
        magic, _, _, _, ncmds = struct.unpack_from("<5I", d, 0)
        assert magic == 0xFEEDFACF, "not a 64-bit Mach-O: " + path
        off, self.segs, syms = 32, [], None
        for _ in range(ncmds):
            cmd, sz = struct.unpack_from("<II", d, off)
            if cmd == 0x19:
                name = d[off + 8:off + 24].rstrip(b"\0").decode()
                vm, vs, fo, fs = struct.unpack_from("<4Q", d, off + 24)
                self.segs.append((name, vm, vs, fo, fs))
            elif cmd == 0x2:
                syms = struct.unpack_from("<4I", d, off + 8)
            off += sz
        symoff, nsyms, stroff, _ = syms
        lst = []
        for i in range(nsyms):
            n_strx, n_type, n_sect, _, n_value = struct.unpack_from("<IBBHQ", d, symoff + 16 * i)
            if n_type & 0xE0 or n_type & 0x0E != 0x0E or n_sect == 0:
                continue
            lst.append((n_value, d[stroff + n_strx:d.index(b"\0", stroff + n_strx)].decode()))
        lst.sort()
        self.list, self.addrs = lst, [a for a, _ in lst]
        self.byname = {}
        for a, n in lst:
            self.byname.setdefault(n, a)

    def seg(self, va):
        for name, vm, vs, fo, fs in self.segs:
            if vm <= va < vm + vs:
                return name
        return None

    def read(self, va, n):
        for name, vm, vs, fo, fs in self.segs:
            if vm <= va < vm + vs and va - vm < fs:
                return self.d[fo + va - vm:fo + va - vm + n]
        return None

    def sym(self, va):
        """(names at the closest symbol address, offset)"""
        i = bisect.bisect_right(self.addrs, va) - 1
        a = self.addrs[i]
        return sorted(n for x, n in self.list[bisect.bisect_left(self.addrs, a):i + 1]), va - a


def main():
    args = sys.argv[1:]
    nbytes = 0
    if "--bytes" in args:
        i = args.index("--bytes")
        nbytes = int(args[i + 1], 0)
        del args[i:i + 2]
    if len(args) < 3:
        sys.exit(__doc__)
    old, new = Kernel(args[0]), Kernel(args[1])
    for a in args[2:]:
        v = int(a, 0)
        va = v if v >= KBASE else KBASE + v
        names, off = old.sym(va)
        nn = next((n for n in names if n in new.byname), None)
        if nn is None:
            print("%#x  %s+%#x  -> no such symbol in the new kernel" % (va, names[0], off))
            continue
        nva = new.byname[nn] + off
        nnames, noff = new.sym(nva)
        verdict = "ok" if nn in nnames else "OTHER (lands in %s+%#x)" % (nnames[0], noff)
        if old.seg(va) not in (None, "__TEXT", "__HIB") and off:
            verdict = "DATA?"
        line = "%#x  %s+%#x  ->  %#x  (%s)" % (va, nn, off, nva, verdict)
        if nbytes:
            ob, nb = old.read(va, nbytes), new.read(nva, nbytes)
            line += "  bytes %s | %s  %s" % (ob.hex() if ob else "?", nb.hex() if nb else "?", "same" if ob == nb else "DIFFER")
        print(line)


if __name__ == "__main__":
    main()
