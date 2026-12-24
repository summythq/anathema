#!/usr/bin/env python3
"""Make a dylib of the arm64e dyld shared cache loadable on its own, so m27aot can recompile it. For frameworks that a
recompiled program needs and that no x86_64 cache has (pipeline/40-aot-portable.sh).

    dsc_normalize.py <install name> <out> [<dyld_shared_cache_arm64e>]      (default: this Mac's own cache)

In the cache an image's segments sit at packed, unaligned addresses, with empty sections at file offset 0. dyld (x86)
maps each segment with mmap, which needs page-aligned addresses and offsets. Every segment keeps its addresses: its
start is rounded down to a page and the file gets the same padding, so code and pointers stay valid. Load commands that
point into __LINKEDIT are moved with it.
"""
import struct, sys

import dsc_uncache

PAGE = 0x1000
LC_SEGMENT_64, LC_SYMTAB, LC_DYSYMTAB = 0x19, 0x2, 0xb
LC_DYLD_INFO, LC_DYLD_INFO_ONLY = 0x22, 0x80000022
LINKEDIT_DATA = {0x1d, 0x1e, 0x26, 0x29, 0x2b, 0x2e, 0x80000033, 0x80000034, 0x36}
S_ZEROFILL = {0x1, 0xc, 0x12}


def main(name, dst, prefix=dsc_uncache.CACHE):
    log = lambda m: print(m, file=sys.stderr)
    cache = dsc_uncache.Cache(prefix)
    idx = dsc_uncache.Index(cache)
    if name not in idx.headers:
        sys.exit(f'{prefix} has no {name}')
    d = dsc_uncache.cut(cache, idx, name)
    # undo the cache's stub/GOT/pointer optimizations first, on the original layout
    unc = dsc_uncache.analyze(d, cache, idx, log)
    if unc['problems']:  # each is a reference that would lead nowhere
        sys.exit('\n'.join(f'uncache: {p}' for p in unc['problems']))
    for fo, w in unc['words'].items():
        struct.pack_into('<I', d, fo, w)
    add_xcache(d, unc)
    ncmds = struct.unpack_from('<I', d, 16)[0]
    cmds, off = [], 32
    for _ in range(ncmds):
        cmd, sz = struct.unpack_from('<II', d, off)
        cmds.append((off, cmd, sz))
        off += sz
    segs = [(o, struct.unpack_from('<16sQQQQ', d, o + 8)) for o, c, _ in cmds if c == LC_SEGMENT_64]
    out = bytearray(d[:0])
    moves = []  # (old_fileoff, old_filesize, new_fileoff_of_that_data)
    cur = 0
    for o, (name, vmaddr, vmsize, fileoff, filesize) in sorted(segs, key=lambda x: x[1][1]):  # file follows vm order
        pad = vmaddr % PAGE
        if vmsize == 0 and filesize == 0:  # empty segment: align it and leave it empty
            struct.pack_into('<QQQQ', d, o + 24, vmaddr - pad, 0, cur, 0)
            for i in range(struct.unpack_from('<I', d, o + 64)[0]):  # its empty sections move with it
                s = o + 72 + i * 80
                assert struct.unpack_from('<Q', d, s + 40)[0] == 0, 'non-empty section in empty segment'
                struct.pack_into('<Q', d, s + 32, vmaddr - pad)
                struct.pack_into('<I', d, s + 48, cur)  # dyld refuses offset 0 on a non-zerofill section
            continue
        if fileoff == 0 and filesize:  # __TEXT holds the header; it is already page aligned in the cache
            assert pad == 0, 'first segment not page aligned'
        nfo = (cur + PAGE - 1) // PAGE * PAGE if filesize or fileoff else cur
        if not filesize:
            nfo = cur
        # __LINKEDIT is never addressed through vm, but its tables must keep 8-byte alignment in the file
        fpad = fileoff % 16 if name.rstrip(b'\0') == b'__LINKEDIT' else pad
        start = nfo + fpad if filesize else nfo
        if filesize:
            out += b'\0' * (start - len(out))
            out += d[fileoff:fileoff + filesize]
            moves.append((fileoff, filesize, start))
            cur = len(out)
        struct.pack_into('<QQQQ', d, o + 24, vmaddr - pad, vmsize + fpad, nfo, filesize + fpad if filesize else 0)
        nsect = struct.unpack_from('<I', d, o + 64)[0]
        for i in range(nsect):
            s = o + 72 + i * 80
            addr = struct.unpack_from('<Q', d, s + 32)[0]
            flags = struct.unpack_from('<I', d, s + 64)[0]
            if flags & 0xff in S_ZEROFILL:
                struct.pack_into('<I', d, s + 48, 0)
            else:
                struct.pack_into('<I', d, s + 48, (nfo + (addr - (vmaddr - pad))) & 0xffffffff)

    relayout_linkedit(d, cmds, out)
    for o, c, _ in cmds:  # dyld_info refuses an image whose __DATA_CONST lacks SG_READ_ONLY
        if c == LC_SEGMENT_64 and d[o + 8:o + 24].rstrip(b'\0') == b'__DATA_CONST':
            struct.pack_into('<I', d, o + 68, struct.unpack_from('<I', d, o + 68)[0] | 0x10)
    sort_segments(d, cmds, out)
    rebuild_exports(d, cmds, out)
    write_chained(d, out, unc)
    hdr_end = 32 + struct.unpack_from('<I', d, 20)[0]
    out[:hdr_end] = d[:hdr_end]
    open(dst, 'wb').write(out)


def relayout_linkedit(d, cmds, out):
    """The extractor packs __LINKEDIT tables at arbitrary (even odd) offsets. Copy each table to a fresh 8-aligned
    spot after the other segments and point its load command there."""
    le = next(o for o, c, _ in cmds if c == LC_SEGMENT_64 and d[o + 8:o + 24].rstrip(b'\0') == b'__LINKEDIT')
    nfo = struct.unpack_from('<Q', d, le + 40)[0]
    del out[nfo:]
    fields = []  # (where the offset is stored, old offset, byte size)
    for o, c, _ in cmds:
        if c == LC_SYMTAB:
            symoff, nsyms, stroff, strsize = struct.unpack_from('<IIII', d, o + 8)
            fields += [(o + 8, symoff, nsyms * 16), (o + 16, stroff, strsize)]
        elif c == LC_DYSYMTAB:
            for k, esz in ((32, 8), (40, 56), (48, 4), (56, 4), (64, 8), (72, 8)):
                off, n = struct.unpack_from('<II', d, o + k)
                fields.append((o + k, off, n * esz))
        elif c in (LC_DYLD_INFO, LC_DYLD_INFO_ONLY):
            for k in (8, 16, 24, 32, 40):
                off, n = struct.unpack_from('<II', d, o + k)
                fields.append((o + k, off, n))
        elif c in LINKEDIT_DATA:
            off, n = struct.unpack_from('<II', d, o + 8)
            fields.append((o + 8, off, n))
    placed = {}
    for _, off, size in sorted(fields, key=lambda f: (f[1], -f[2])):
        if (off, size) in placed or (off == 0 and size == 0):
            continue
        out += b'\0' * (-len(out) % 8)
        placed[(off, size)] = len(out)
        out += d[off:off + size]
    for where, off, size in fields:
        struct.pack_into('<I', d, where, placed.get((off, size), 0))
    out += b'\0' * (-len(out) % 8)
    struct.pack_into('<QQQ', d, le + 32, (len(out) - nfo + PAGE - 1) // PAGE * PAGE, nfo, len(out) - nfo)


def sort_segments(d, cmds, out):
    """The cache lays an image's segments out by kind (all __AUTH together, all __DATA together), so __AUTH can sit
    above __DATA. dyld wants load commands in ascending vm order. Extracted images carry no rebase or bind info, so
    the only thing keyed to segment order is the section ordinal in each nlist's n_sect: renumber those."""
    segc = [(o, sz) for o, c, sz in cmds if c == LC_SEGMENT_64]
    blobs = [bytes(d[o:o + sz]) for o, sz in segc]
    order = sorted(range(len(blobs)), key=lambda i: struct.unpack_from('<Q', blobs[i], 24)[0])
    if order == list(range(len(blobs))):
        return
    nsect = [struct.unpack_from('<I', b, 64)[0] for b in blobs]
    first_old = [1 + sum(nsect[:i]) for i in range(len(blobs))]
    remap, k = {}, 1
    for i in order:
        for j in range(nsect[i]):
            remap[first_old[i] + j] = k + j
        k += nsect[i]
    # segment commands are contiguous in these images; rewrite that run in sorted order
    start = segc[0][0]
    assert all(segc[i + 1][0] == segc[i][0] + segc[i][1] for i in range(len(segc) - 1)), 'segment commands not contiguous'
    d[start:start + sum(sz for _, sz in segc)] = b''.join(blobs[i] for i in order)
    for o, c, sz in cmds:
        if c == LC_SYMTAB:
            symoff, nsyms = struct.unpack_from('<II', d, o + 8)
            for i in range(nsyms):
                e = symoff + i * 16 + 5
                if out[e]:
                    out[e] = remap[out[e]]


def uleb(v):
    b = bytearray()
    while True:
        x = v & 0x7f
        v >>= 7
        b.append(x | (0x80 if v else 0))
        if not v:
            return bytes(b)


def build_trie(entries):
    """entries: {name(bytes): (flags, offset)} -> export trie bytes (the format ld64 writes)."""
    root = {}
    for name, val in entries.items():
        n = root
        for ch in name:
            n = n.setdefault(ch, {})
        n[None] = val
    nodes = []

    def walk(n, prefix=b''):
        # compress single-child chains into edge labels
        node = {'val': n.get(None), 'kids': []}
        nodes.append(node)
        for ch, child in sorted((k, v) for k, v in n.items() if k is not None):
            label = bytes([ch])
            while None not in child and len(child) == 1:
                (c2, child), = child.items()
                label += bytes([c2])
            node['kids'].append((label, walk(child)))
        return node

    walk(root)
    for x in nodes:
        x['off'] = 0
    while True:
        off, changed = 0, False
        for x in nodes:
            if x['off'] != off:
                x['off'], changed = off, True
            term = b''
            if x['val']:
                term = uleb(x['val'][0]) + uleb(x['val'][1])
            size = len(uleb(len(term))) + len(term) + 1
            for label, k in x['kids']:
                size += len(label) + 1 + len(uleb(k['off']))
            off += size
        if not changed:
            break
    b = bytearray()
    for x in nodes:
        term = uleb(x['val'][0]) + uleb(x['val'][1]) if x['val'] else b''
        b += uleb(len(term)) + term + bytes([len(x['kids'])])
        for label, k in x['kids']:
            b += label + b'\0' + uleb(k['off'])
    while len(b) % 8:
        b.append(0)
    return bytes(b)


def rebuild_exports(d, cmds, out):
    """The extractor leaves LC_DYLD_EXPORTS_TRIE empty (the cache keeps exports in its own trie). Rebuild it from the
    symtab's defined external symbols and append it to __LINKEDIT."""
    trie_cmd = next((o for o, c, _ in cmds if c == 0x80000033), None)
    if trie_cmd is None or struct.unpack_from('<I', d, trie_cmd + 12)[0]:
        return
    sym = next(o for o, c, _ in cmds if c == LC_SYMTAB)
    symoff, nsyms, stroff, _ = struct.unpack_from('<IIII', d, sym + 8)
    segs = [struct.unpack_from('<16sQQQQ', d, o + 8) for o, c, _ in cmds if c == LC_SEGMENT_64]
    base = next(v for n, v, *_ in segs if n.rstrip(b'\0') == b'__TEXT')
    entries = {}
    for i in range(nsyms):
        strx, typ, sect, desc, val = struct.unpack_from('<IBBHQ', out, symoff + i * 16)
        if typ & 0xe0 or not typ & 1 or typ & 0x0e != 0x0e:  # stabs, non-external, not N_SECT
            continue
        name = bytes(out[stroff + strx:out.index(b'\0', stroff + strx)])
        entries[name] = (0x04 if desc & 0x80 else 0, val - base)
    trie = build_trie(entries)
    le = next(o for o, c, _ in cmds if c == LC_SEGMENT_64 and d[o + 8:o + 24].rstrip(b'\0') == b'__LINKEDIT')
    out += b'\0' * (-len(out) % 8)
    pos = len(out)
    out += trie
    vmaddr, vmsize, fileoff, filesize = struct.unpack_from('<QQQQ', d, le + 24)
    filesize = len(out) - fileoff
    struct.pack_into('<QQ', d, le + 32, (filesize + PAGE - 1) // PAGE * PAGE, fileoff)
    struct.pack_into('<Q', d, le + 48, filesize)
    struct.pack_into('<II', d, trie_cmd + 8, pos, len(trie))


DROPPABLE = {0x2a, 0x1e, 0x14, 0x1d}  # source version, split info, sub_client, code signature


def add_xcache(d, unc):
    """Insert the __XCACHE segment (stubs + GOT) right after __TEXT's load command, and an empty
    LC_DYLD_CHAINED_FIXUPS to fill in at the end. The segment's bytes go at the end of d; layout moves them."""
    x = unc['xcache']
    xvm, data = x['vm'], x['data']
    ncmds, sizeofcmds = struct.unpack_from('<II', d, 16)
    cmds, o = [], 32
    for _ in range(ncmds):
        c, sz = struct.unpack_from('<II', d, o)
        cmds.append((o, c, sz))
        o += sz
    first = min(struct.unpack_from('<I', d, so + 48)[0] for o2, c, _ in cmds if c == LC_SEGMENT_64
                for so in [o2 + 72 + i * 80 for i in range(struct.unpack_from('<I', d, o2 + 64)[0])]
                if struct.unpack_from('<I', d, so + 48)[0])
    sects = x['sects']
    seg = struct.pack('<II16sQQQQIIII', LC_SEGMENT_64, 72 + 80 * len(sects), x['name'].encode(), xvm, len(data),
                      len(d), len(data), 3, 3, len(sects), 0)
    for name, addr, size, flags, r2 in sects:
        seg += struct.pack('<16s16sQQIIIIIIII', name.encode(), x['name'].encode(), addr, size, len(d) + addr - xvm,
                           3 if name != '__objc_stubs' else 2, 0, 0, flags, 0, r2, 0)
    chained = struct.pack('<IIII', 0x80000034, 16, 0, 0)

    def build(drop_empty):
        """New load commands and the old->new section ordinal map."""
        blobs, remap, old_n, new_n = [], {}, 0, 0
        for o2, c, sz in cmds:
            if c in DROPPABLE and drop_empty:
                continue
            if c != LC_SEGMENT_64:
                blobs.append(bytes(d[o2:o2 + sz]))
                continue
            nsect = struct.unpack_from('<I', d, o2 + 64)[0]
            kept = []
            for i in range(nsect):
                so = o2 + 72 + i * 80
                old_n += 1
                if drop_empty and struct.unpack_from('<Q', d, so + 40)[0] == 0:
                    remap[old_n] = None
                    continue
                kept.append(bytes(d[so:so + 80]))
                new_n += 1
                remap[old_n] = new_n
            hdr = bytearray(d[o2:o2 + 72])
            struct.pack_into('<I', hdr, 64, len(kept))
            struct.pack_into('<I', hdr, 4, 72 + 80 * len(kept))
            blobs.append(bytes(hdr) + b''.join(kept))
            if d[o2 + 8:o2 + 24].rstrip(b'\0') == b'__TEXT':
                blobs.append(seg)
                new_n += len(sects)
        blobs.append(chained)
        # a symbol in a dropped empty section moves to the kept section before it
        last = 1
        for k in sorted(remap):
            if remap[k] is None:
                remap[k] = last
            last = remap[k]
        return blobs, remap

    blobs, remap = build(False)
    if 32 + sum(map(len, blobs)) > first:
        blobs, remap = build(True)
    hdr = b''.join(blobs)
    if 32 + len(hdr) > first:
        raise SystemExit(f'no header room for __XCACHE: need {32 + len(hdr):#x}, first section at {first:#x}')
    d[32:32 + max(sizeofcmds, len(hdr))] = hdr + b'\0' * max(0, sizeofcmds - len(hdr))
    struct.pack_into('<II', d, 16, len(blobs), len(hdr))
    for o2, c, _ in load_cmds(d):
        if c == LC_SYMTAB:
            symoff, nsyms = struct.unpack_from('<II', d, o2 + 8)
            for i in range(nsyms):
                e = symoff + i * 16 + 5
                if d[e]:
                    d[e] = remap[d[e]]
    d += data


def load_cmds(d):
    n = struct.unpack_from('<I', d, 16)[0]
    o, out = 32, []
    for _ in range(n):
        c, s = struct.unpack_from('<II', d, o)
        out.append((o, c, s))
        o += s
    return out


def write_chained(d, out, unc):
    """Write every pointer as a DYLD_CHAINED_PTR_64_OFFSET chain entry and append LC_DYLD_CHAINED_FIXUPS data."""
    segs = []
    for o, c, _ in load_cmds(d):
        if c == LC_SEGMENT_64:
            name, va, vs, fo, fs = struct.unpack_from('<16sQQQQ', d, o + 8)
            segs.append((name.rstrip(b'\0'), va, vs, fo, fs))
    base = next(va for n, va, *_ in segs if n == b'__TEXT')
    imports = sorted(unc['imports'].items(), key=lambda kv: kv[1])
    by_seg = {}
    for loc, fx in unc['fixups'].items():
        si = next(i for i, (n, va, vs, fo, fs) in enumerate(segs) if va <= loc < va + vs)
        by_seg.setdefault(si, []).append(loc)
    starts = bytearray(4 + 4 * len(segs))
    struct.pack_into('<I', starts, 0, len(segs))
    for si, locs in sorted(by_seg.items()):
        n, va, vs, fo, fs = segs[si]
        locs.sort()
        npages = (vs + PAGE - 1) // PAGE
        pstart = [0xffff] * npages
        for k, loc in enumerate(locs):
            pg = (loc - va) // PAGE
            if pstart[pg] == 0xffff:
                pstart[pg] = (loc - va) % PAGE
            nxt = locs[k + 1] if k + 1 < len(locs) and (locs[k + 1] - va) // PAGE == pg else None
            step = (nxt - loc) // 4 if nxt else 0
            assert step < 0x1000 and loc % 4 == 0
            fx = unc['fixups'][loc]
            if fx[0] == 'rebase':
                v = (fx[1] - base) | (fx[2] << 36) | (step << 51)
            else:
                v = fx[1] | (step << 51) | (1 << 63)
                assert fx[1] < (1 << 24)
            assert loc < va + fs, f'fixup {loc:#x} past file data of {n}'
            struct.pack_into('<Q', out, fo + loc - va, v)
        starts += b'\0' * (-len(starts) % 8)
        struct.pack_into('<I', starts, 4 + 4 * si, len(starts))
        starts += struct.pack('<IHHQIH', 22 + 2 * npages, PAGE, 6, va - base, 0, npages)
        starts += struct.pack(f'<{npages}H', *pstart)
    syms = bytearray(b'\0')
    imp = bytearray()
    for (name, ordn, addend), _ in imports:
        off = len(syms)
        syms += name.encode() + b'\0'
        assert off < (1 << 23) and -0x80 <= addend < (1 << 31)
        imp += struct.pack('<Ii', (ordn & 0xff) | (off << 9), addend)
    hdr_sz = 32
    starts_off = hdr_sz
    imports_off = starts_off + len(starts)
    imports_off += -imports_off % 4
    symbols_off = imports_off + len(imp)
    blob = bytearray(struct.pack('<IIIIIII', 0, starts_off, imports_off, symbols_off, len(imports), 2, 0))
    blob += b'\0' * (starts_off - len(blob)) + starts
    blob += b'\0' * (imports_off - len(blob)) + imp + syms
    out += b'\0' * (-len(out) % 8)
    pos = len(out)
    out += blob
    out += b'\0' * (-len(out) % 8)
    cmds = load_cmds(d)
    le = next(o for o, c, _ in cmds if c == LC_SEGMENT_64 and d[o + 8:o + 24].rstrip(b'\0') == b'__LINKEDIT')
    fileoff = struct.unpack_from('<Q', d, le + 40)[0]
    struct.pack_into('<Q', d, le + 32, (len(out) - fileoff + PAGE - 1) // PAGE * PAGE)
    struct.pack_into('<Q', d, le + 48, len(out) - fileoff)
    ch = next(o for o, c, _ in cmds if c == 0x80000034)
    struct.pack_into('<II', d, ch + 8, pos, len(blob))


if __name__ == '__main__':
    main(*sys.argv[1:])
