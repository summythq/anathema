#!/usr/bin/env python3
"""Port an anathema-xboot early-marker blob (xmark.bin) from one macOS 27 x86_64 kernel to another.

usage: xmark-port.py OLD_KERNEL NEW_KERNEL IN OUT [--drop SITE ...] [--keep-htt]     (sites in hex, e.g. 102550)

Used for 27.2.1 (26B131) -> 27.3 RC -> 27.3 (KDK 26C60), and it works for any two builds of the same kernel. Both kernels
are the unstripped KDK files (System/Library/Kernels/kernel), no tools needed. Every entry is moved by symbol:
the site and the cave are found at the same offset inside the same function / data symbol in the new kernel, the
expected bytes are re-read from the new kernel, and the two rel32s in each cave (the copy of the call it
replaced, and the jump back to site+len) are recomputed. An entry is refused (script stops) when the site no longer
matches by name: a call site whose callee resolved to another symbol, a cave that is not zero in the new kernel,
or a site that has no symbol. Entries in __HIB (below 0x200000) are not moved, give them to --drop.

--keep-htt: the 27.2.1 blob's cpuid cave (site 0x3e6fed in 27.3) masks CPUID.1:EDX with 0xefffffff, which clears HTT
(bit 28). With HTT off the 27.3 kernel computes 1 logical cpu per package against 2 cores and divides by zero in
cpu_thread_alloc, so any machine with 2 or more cores panics. The flag rewrites that mask to 0xffffffff in the ported
caves (the hypervisor, x2APIC and MONITOR masks in ECX stay). Without it the script only prints a warning.

blob format (see xmark-drop.py): "MARK", u32 count, per entry u64 site, u8 site_len, 8 expected bytes, u64 cave,
u16 cave_len, cave code. site and cave are loader addresses (kernel VA minus 0xffffff8000000000).
"""
import bisect, struct, sys

KBASE = 0xFFFFFF8000000000
HTT_MASK = bytes.fromhex("4181e7ffffffef")    # and r15d, 0xefffffff   (clears CPUID.1:EDX bit 28, HTT)


class Kernel:
    def __init__(self, path):
        d = self.d = open(path, "rb").read()
        magic, _, _, _, ncmds = struct.unpack_from("<5I", d, 0)
        assert magic == 0xFEEDFACF, "not a 64-bit Mach-O: " + path
        off, self.segs, syms = 32, [], None
        for _ in range(ncmds):
            cmd, sz = struct.unpack_from("<II", d, off)
            if cmd == 0x19:
                vm, vs, fo, fs = struct.unpack_from("<4Q", d, off + 24)
                self.segs.append((vm, vs, fo, fs))
            elif cmd == 0x2:
                syms = struct.unpack_from("<4I", d, off + 8)
            off += sz
        symoff, nsyms, stroff, _ = syms
        lst = []
        for i in range(nsyms):
            n_strx, n_type, n_sect, _, n_value = struct.unpack_from("<IBBHQ", d, symoff + 16 * i)
            if n_type & 0xE0 or n_type & 0x0E != 0x0E or n_sect == 0:
                continue
            e = d.index(b"\0", stroff + n_strx)
            lst.append((n_value, d[stroff + n_strx:e].decode()))
        lst.sort()
        self.addrs = [a for a, _ in lst]
        self.names = lst
        self.byname = {}
        for a, n in lst:
            self.byname.setdefault(n, a)

    def off(self, va):
        for vm, vs, fo, fs in self.segs:
            if vm <= va < vm + vs:
                return fo + va - vm if va - vm < fs else None
        return None

    def read(self, va, n):
        o = self.off(va)
        return None if o is None else self.d[o:o + n]

    def sym(self, va):
        """(name, offset) of the symbol at or before va: every alias at that address, first one in name order"""
        i = bisect.bisect_right(self.addrs, va) - 1
        a = self.addrs[i]
        names = sorted(n for x, n in self.names[bisect.bisect_left(self.addrs, a):i + 1])
        return names, va - a


def mapva(old, new, va):
    names, off = old.sym(va)
    for n in names:
        if n in new.byname:
            return new.byname[n] + off, n, off
    sys.exit("no symbol for %#x in the new kernel (old: %s+%#x)" % (va, names[0], off))


def rel(buf, at, end_va, target):
    struct.pack_into("<i", buf, at, target - end_va)


def main():
    args = sys.argv[1:]
    drop = set()
    keep_htt = "--keep-htt" in args
    if keep_htt:
        args.remove("--keep-htt")
    while "--drop" in args:
        i = args.index("--drop")
        drop.add(int(args[i + 1], 16))
        del args[i:i + 2]
    if len(args) != 4:
        sys.exit(__doc__)
    old, new = Kernel(args[0]), Kernel(args[1])
    b = open(args[2], "rb").read()
    assert b[:4] == b"MARK"
    n = struct.unpack_from("<I", b, 4)[0]
    out, o, kept = bytearray(), 8, 0
    for i in range(n):
        site, slen = struct.unpack_from("<QB", b, o)
        exp = b[o + 9:o + 17]
        cave, clen = struct.unpack_from("<QH", b, o + 17)
        code = bytearray(b[o + 27:o + 27 + clen])
        o += 27 + clen
        if site in drop:
            print("entry %2d site %#x dropped" % (i, site))
            continue
        if site < 0x200000:
            sys.exit("entry %d: site %#x is in __HIB, drop it with --drop %x" % (i, site, site))
        sv, cv = KBASE + site, KBASE + cave
        assert old.read(sv, 8) == exp, "entry %d: the blob does not match the old kernel at %#x" % (i, site)
        nsv, nm, off = mapva(old, new, sv)
        ncv, _, _ = mapva(old, new, cv)
        if new.read(ncv, clen) != bytes(clen):
            sys.exit("entry %d: cave %#x is not zero padding in the new kernel" % (i, ncv))
        nexp = new.read(nsv, 8)
        if slen == 5 and exp[0] == 0xE8:
            # marker + copy of the call + jump back: [..10) marker, e8 rel32 call, e9 rel32 back
            assert clen == 20 and code[10] == 0xE8 and code[15] == 0xE9, "entry %d: unexpected cave layout" % i
            t_old = sv + 5 + struct.unpack_from("<i", exp, 1)[0]
            t_new = nsv + 5 + struct.unpack_from("<i", nexp, 1)[0]
            if old.sym(t_old) != new.sym(t_new):
                sys.exit("entry %d: the call at the site now goes to %s, it went to %s" % (i, new.sym(t_new), old.sym(t_old)))
            assert t_old == cv + 15 + struct.unpack_from("<i", code, 11)[0], "entry %d: cave call differs from the site's" % i
            rel(code, 11, ncv + 15, t_new)
            rel(code, 16, ncv + 20, nsv + 5)
        else:
            # copy of the replaced instructions (position independent) + a final jump back
            first = old.read(sv, slen)    # the blob keeps only 8 expected bytes, the site can be longer
            assert code[-5] == 0xE9 and code[:slen] == first and new.read(nsv, slen) == first, \
                "entry %d: cannot port this cave layout (the replaced instructions are not position independent)" % i
            rel(code, clen - 4, ncv + clen, nsv + slen)
        j = code.find(HTT_MASK)
        if j >= 0 and keep_htt:
            code[j + 6] = 0xFF
            print("entry %2d: HTT mask 0xefffffff -> 0xffffffff (--keep-htt)" % i)
        elif j >= 0:
            print("entry %2d: WARNING the cave clears CPUID HTT, 27.3 panics on 2+ cores (use --keep-htt)" % i)
        out += struct.pack("<QB", nsv - KBASE, slen) + nexp + struct.pack("<QH", ncv - KBASE, clen) + code
        kept += 1
        print("entry %2d site %#x -> %#x (%s+%#x), cave %#x -> %#x" % (i, site, nsv - KBASE, nm, off, cave, ncv - KBASE))
    open(args[3], "wb").write(b"MARK" + struct.pack("<I", kept) + out)
    print("%d -> %d entries" % (n, kept))


if __name__ == "__main__":
    main()
