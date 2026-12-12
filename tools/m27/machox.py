"""Mach-O helpers for the 27 x86_64 root build: slice selection and weak-import patching."""
import struct

FAT_MAGIC = 0xCAFEBABE
FAT_MAGIC_64 = 0xCAFEBABF
MH_MAGIC_64 = 0xFEEDFACF
CPU_X86_64 = 0x01000007
CPU_ARM64 = 0x0100000C

LC_DYLD_INFO = 0x22
LC_DYLD_INFO_ONLY = 0x80000022
LC_DYLD_CHAINED_FIXUPS = 0x80000034
LC_SYMTAB = 0x2
LC_LOAD_DYLIB = 0xC
LC_LAZY_LOAD_DYLIB = 0x20
LC_LOAD_WEAK_DYLIB = 0x80000018
LC_REEXPORT_DYLIB = 0x8000001F
LC_LOAD_UPWARD_DYLIB = 0x80000023
DYLIB_CMDS = (LC_LOAD_DYLIB, LC_LOAD_WEAK_DYLIB, LC_REEXPORT_DYLIB, LC_LOAD_UPWARD_DYLIB, LC_LAZY_LOAD_DYLIB)
MH_EXECUTE, MH_DYLIB, MH_BUNDLE = 2, 6, 8


def kind(head):
    """Classify the first 8 bytes: 'fat', 'thin', or None."""
    if len(head) < 8:
        return None
    be = struct.unpack('>I', head[:4])[0]
    if be in (FAT_MAGIC, FAT_MAGIC_64):
        # Java class files share CAFEBABE; a fat header has a small arch count.
        n = struct.unpack('>I', head[4:8])[0]
        return 'fat' if 0 < n < 32 else None
    le = struct.unpack('<I', head[:4])[0]
    if le == MH_MAGIC_64:
        return 'thin'
    return None


def slices(data):
    """Return [(cputype, cpusubtype, offset, size)] for a fat or thin 64-bit Mach-O."""
    k = kind(data[:8])
    if k == 'thin':
        ct, cs = struct.unpack('<ii', data[4:12])
        return [(ct & 0xFFFFFFFF, cs & 0xFFFFFFFF, 0, len(data))]
    if k != 'fat':
        return []
    magic, n = struct.unpack('>II', data[:8])
    out = []
    off = 8
    for _ in range(n):
        if magic == FAT_MAGIC:
            ct, cs, o, s, _a = struct.unpack('>iiIII', data[off:off + 20])
            off += 20
        else:
            ct, cs, o, s, _a, _r = struct.unpack('>iiQQII', data[off:off + 32])
            off += 32
        out.append((ct & 0xFFFFFFFF, cs & 0xFFFFFFFF, o, s))
    return out


def x86_slice(data):
    """Return the x86_64 slice bytes (prefer x86_64 ALL over x86_64h), or None."""
    cands = [s for s in slices(data) if s[0] == CPU_X86_64]
    if not cands:
        return None
    cands.sort(key=lambda s: 0 if (s[1] & 0xFF) == 3 else 1)
    _, _, o, s = cands[0]
    return data[o:o + s]


def has_arm(data):
    return any(s[0] == CPU_ARM64 for s in slices(data))


def _load_commands(buf):
    ncmds, sizeofcmds = struct.unpack('<II', buf[16:24])
    off = 32
    for _ in range(ncmds):
        cmd, size = struct.unpack('<II', buf[off:off + 8])
        yield cmd, off, size
        off += size


def weaken(thin, names):
    """Mark imports whose names are in `names` as weak. Returns (new_bytes, count)."""
    if not names:
        return thin, 0
    buf = bytearray(thin)
    count = 0
    for cmd, off, _size in _load_commands(buf):
        if cmd == LC_DYLD_CHAINED_FIXUPS:
            dataoff, _datasize = struct.unpack('<II', buf[off + 8:off + 16])
            (_ver, _starts, imp_off, sym_off, imp_count, imp_fmt,
             sym_fmt) = struct.unpack('<7I', buf[dataoff:dataoff + 28])
            if sym_fmt != 0:
                continue
            base = dataoff + imp_off
            syms = dataoff + sym_off
            esz = {1: 4, 2: 8, 3: 16}[imp_fmt]
            for i in range(imp_count):
                p = base + i * esz
                if imp_fmt in (1, 2):
                    v = struct.unpack('<I', buf[p:p + 4])[0]
                    name_off = v >> 9
                    weak_bit = 1 << 8
                    width = 4
                else:
                    v = struct.unpack('<Q', buf[p:p + 8])[0]
                    name_off = v >> 32
                    weak_bit = 1 << 16
                    width = 8
                s = syms + name_off
                e = buf.index(b'\0', s)
                if buf[s:e].decode('utf-8', 'replace') in names and not v & weak_bit:
                    v |= weak_bit
                    buf[p:p + width] = v.to_bytes(width, 'little')
                    count += 1
        elif cmd in (LC_DYLD_INFO, LC_DYLD_INFO_ONLY):
            f = struct.unpack('<10I', buf[off + 8:off + 48])
            for o, sz in ((f[2], f[3]), (f[6], f[7])):  # bind, lazy_bind
                count += _weaken_opcodes(buf, o, sz, names)
        elif cmd == LC_SYMTAB:
            # keep the symbol table consistent: N_WEAK_REF on the undefined entries
            symoff, nsyms, stroff, _strsize = struct.unpack('<4I', buf[off + 8:off + 24])
            for i in range(nsyms):
                p = symoff + i * 16
                strx, ntype, _sect, desc = struct.unpack('<IBBH', buf[p:p + 8])
                if ntype & 0x0E != 0 or not ntype & 0x01:
                    continue
                s = stroff + strx
                e = buf.index(b'\0', s)
                if buf[s:e].decode('utf-8', 'replace') in names:
                    struct.pack_into('<H', buf, p + 6, desc | 0x40)
    return bytes(buf), count


def _weaken_opcodes(buf, start, size, names):
    """Walk bind opcodes; set the weak-import flag on SET_SYMBOL_TRAILING_FLAGS_IMM for missing names."""
    p, end, n = start, start + size, 0

    def uleb(q):
        while buf[q] & 0x80:
            q += 1
        return q + 1

    while p < end:
        b = buf[p]
        op, imm = b & 0xF0, b & 0x0F
        p += 1
        if op == 0x40:  # SET_SYMBOL_TRAILING_FLAGS_IMM
            e = buf.index(b'\0', p)
            if buf[p:e].decode('utf-8', 'replace') in names and not imm & 1:
                buf[p - 1] = op | imm | 1
                n += 1
            p = e + 1
        elif op in (0x20, 0x60, 0x80, 0xA0):  # ordinal_uleb, addend_sleb, add_addr_uleb, do_bind_add_addr_uleb
            p = uleb(p)
        elif op == 0x70:  # SET_SEGMENT_AND_OFFSET_ULEB
            p = uleb(p)
        elif op == 0xC0:  # DO_BIND_ULEB_TIMES_SKIPPING_ULEB
            p = uleb(uleb(p))
        elif op == 0xF0:  # THREADED
            if imm == 0:
                p = uleb(p)
        # 0x00 DONE, 0x10 ORDINAL_IMM, 0x30 SPECIAL_IMM, 0x50 TYPE_IMM, 0x90 DO_BIND, 0xB0 IMM_SCALED: no operands
    return n


def imports(thin):
    """Return set of (name, weak) for non-weak imports via chained fixups or bind opcodes."""
    buf = thin
    out = {}
    for cmd, off, _ in _load_commands(buf):
        if cmd == LC_DYLD_CHAINED_FIXUPS:
            dataoff = struct.unpack('<I', buf[off + 8:off + 12])[0]
            (_v, _s, imp_off, sym_off, imp_count, imp_fmt, sym_fmt) = struct.unpack(
                '<7I', buf[dataoff:dataoff + 28])
            esz = {1: 4, 2: 8, 3: 16}[imp_fmt]
            for i in range(imp_count):
                p = dataoff + imp_off + i * esz
                if imp_fmt in (1, 2):
                    v = struct.unpack('<I', buf[p:p + 4])[0]
                    no, w = v >> 9, bool(v & (1 << 8))
                else:
                    v = struct.unpack('<Q', buf[p:p + 8])[0]
                    no, w = v >> 32, bool(v & (1 << 16))
                s = dataoff + sym_off + no
                e = buf.index(b'\0', s)
                out[buf[s:e].decode('utf-8', 'replace')] = w
    return out


def filetype(thin):
    return struct.unpack('<I', thin[12:16])[0]


def dylibs(thin):
    """[(load command, install name)] of the dylib load commands in order: a bind's library ordinal N is entry N-1."""
    out = []
    for cmd, off, size in _load_commands(thin):
        if cmd in DYLIB_CMDS:
            no = struct.unpack('<I', thin[off + 8:off + 12])[0]
            out.append((cmd, thin[off + no:off + size].split(b'\0')[0].decode('utf-8', 'replace')))
    return out


def weaken_dylibs(thin, names):
    """Turn the LC_LOAD_DYLIB of the install names in `names` into LC_LOAD_WEAK_DYLIB (same layout), so dyld skips
    a library the target does not have. Returns (new_bytes, count)."""
    buf = bytearray(thin)
    count = 0
    for cmd, off, size in _load_commands(buf):
        if cmd == LC_LOAD_DYLIB:
            no = struct.unpack('<I', buf[off + 8:off + 12])[0]
            if bytes(buf[off + no:off + size]).split(b'\0')[0].decode('utf-8', 'replace') in names:
                struct.pack_into('<I', buf, off, LC_LOAD_WEAK_DYLIB)
                count += 1
    return bytes(buf), count


def _special_ordinal(o, bits):
    """a bind's library ordinal: 1.. an index into dylibs(), 0 self, -1 main executable, -2 flat lookup, -3 weak lookup"""
    return o - (1 << bits) if o > (1 << bits) - 16 else o


def bind_imports(thin):
    """[(name, library ordinal, weak)] of every bind of a thin slice, from chained fixups or bind opcodes.
    Unlike imports() this keeps the library, which a check against a specific dylib's exports needs. As dyld does, the
    chained fixups win when an image has both (m27aot's executables keep a stale LC_DYLD_INFO next to them)."""
    out, opcodes = [], []
    for cmd, off, _ in _load_commands(thin):
        if cmd == LC_DYLD_CHAINED_FIXUPS:
            dataoff = struct.unpack('<I', thin[off + 8:off + 12])[0]
            (_v, _s, imp_off, sym_off, imp_count, imp_fmt, sym_fmt) = struct.unpack('<7I', thin[dataoff:dataoff + 28])
            if sym_fmt != 0:
                continue
            esz = {1: 4, 2: 8, 3: 16}[imp_fmt]
            for i in range(imp_count):
                p = dataoff + imp_off + i * esz
                if imp_fmt in (1, 2):
                    v = struct.unpack('<I', thin[p:p + 4])[0]
                    no, w, o = v >> 9, bool(v & (1 << 8)), _special_ordinal(v & 0xFF, 8)
                else:
                    v = struct.unpack('<Q', thin[p:p + 8])[0]
                    no, w, o = v >> 32, bool(v & (1 << 16)), _special_ordinal(v & 0xFFFF, 16)
                s = dataoff + sym_off + no
                out.append((thin[s:thin.index(b'\0', s)].decode('utf-8', 'replace'), o, w))
            return out
        elif cmd in (LC_DYLD_INFO, LC_DYLD_INFO_ONLY):
            f = struct.unpack('<10I', thin[off + 8:off + 48])
            for o, sz in ((f[2], f[3]), (f[6], f[7])):  # bind, lazy_bind
                opcodes.extend(_bind_opcodes(thin, o, sz))
    return opcodes


def _bind_opcodes(buf, start, size):
    """the (name, ordinal, weak) every DO_BIND of a bind opcode stream resolves"""
    p, end, out = start, start + size, []
    name, ordinal, weak = None, 0, False

    def uleb(q):
        v = sh = 0
        while True:
            c = buf[q]
            q += 1
            v |= (c & 0x7F) << sh
            sh += 7
            if not c & 0x80:
                return v, q

    while p < end:
        b = buf[p]
        op, imm = b & 0xF0, b & 0x0F
        p += 1
        if op == 0x10:  # SET_DYLIB_ORDINAL_IMM
            ordinal = imm
        elif op == 0x20:  # SET_DYLIB_ORDINAL_ULEB
            ordinal, p = uleb(p)
        elif op == 0x30:  # SET_DYLIB_SPECIAL_IMM
            ordinal = imm - 16 if imm else 0
        elif op == 0x40:  # SET_SYMBOL_TRAILING_FLAGS_IMM
            e = buf.index(b'\0', p)
            name, weak = buf[p:e].decode('utf-8', 'replace'), bool(imm & 1)
            p = e + 1
        elif op in (0x60, 0x70, 0x80):  # addend_sleb, segment_and_offset_uleb, add_addr_uleb
            _, p = uleb(p)
        elif op in (0x90, 0xA0, 0xB0, 0xC0):  # the DO_BIND forms
            if op == 0xA0:
                _, p = uleb(p)
            elif op == 0xC0:
                _, p = uleb(p)
                _, p = uleb(p)
            if name is not None:
                out.append((name, ordinal, weak))
        elif op == 0xD0:  # THREADED (arm64e): not in x86_64 images
            if imm == 0:
                _, p = uleb(p)
        # 0x00 DONE, 0x50 TYPE_IMM: no operands
    return out
