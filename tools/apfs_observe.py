#!/usr/bin/env python3
"""Print the on-disk choices of an APFS container that our writer (crates/anathema-media/src/apfs_write.rs) also
has to make, so they can be compared with an Apple-made container (e.g. one `newfs_apfs` wrote in a macOS guest).

Read only. Black-box observation from the Apple File System Reference's structure layouts; stdlib only.

    tools/apfs_observe.py IMAGE [--offset BYTES]
"""
import struct
import sys

args = sys.argv[1:]
off = 0
if '--offset' in args:
    i = args.index('--offset')
    off = int(args[i + 1])
    del args[i:i + 2]
f = open(args[0], 'rb')
BS = 4096


def blk(n, cnt=1):
    f.seek(off + n * BS)
    return f.read(BS * cnt)


u16 = lambda b, o: struct.unpack_from('<H', b, o)[0]
u32 = lambda b, o: struct.unpack_from('<I', b, o)[0]
u64 = lambda b, o: struct.unpack_from('<Q', b, o)[0]


def fletcher_ok(b):
    lo = hi = 0
    for (w,) in struct.iter_unpack('<I', b[8:]):
        lo = (lo + w) % 0xFFFFFFFF
        hi = (hi + lo) % 0xFFFFFFFF
    c1 = 0xFFFFFFFF - (lo + hi) % 0xFFFFFFFF
    c2 = 0xFFFFFFFF - (lo + c1) % 0xFFFFFFFF
    return (c2 << 32 | c1) == u64(b, 0)


def hdr(b):
    return f'oid {u64(b, 8)} xid {u64(b, 16)} type {u32(b, 24):#x} sub {u32(b, 28):#x}'


def node_entries(b, ks=0, vs=0):
    fl, n = u16(b, 32), u32(b, 36)
    toc = 56 + u16(b, 40)
    kst = toc + u16(b, 42)
    ve = len(b) - (40 if fl & 1 else 0)
    for i in range(n):
        if fl & 4:
            ko, vo = u16(b, toc + 4 * i), u16(b, toc + 4 * i + 2)
            kl, vl = ks, (vs if fl & 2 else 8)
        else:
            ko, kl, vo, vl = struct.unpack_from('<HHHH', b, toc + 8 * i)
        yield b[kst + ko:kst + ko + kl], (b[ve - vo:ve - vo + vl] if vo != 0xFFFF else None)


def node_desc(b):
    s = f'flags {u16(b, 32):#x} level {u16(b, 34)} nkeys {u32(b, 36)} toc {u16(b, 42)} free ({u16(b, 44)},{u16(b, 46)}) kfl ({u16(b, 48):#x},{u16(b, 50)}) vfl ({u16(b, 52):#x},{u16(b, 54)})'
    if u16(b, 32) & 1:
        i = BS - 40
        s += f' | info flags {u32(b, i):#x} node {u32(b, i + 4)} ksize {u32(b, i + 8)} vsize {u32(b, i + 12)} longest {u32(b, i + 16)}/{u32(b, i + 20)} keys {u64(b, i + 24)} nodes {u64(b, i + 32)}'
    return s


def omap_lookup(root, oid):
    b = blk(root)
    best = None
    for k, v in node_entries(b, 16, 16):
        if u64(k, 0) <= oid:
            best = (k, v)
    if best is None:
        return None
    if u16(b, 32) & 2:
        return u64(best[1], 8) if u64(best[0], 0) == oid else None
    return omap_lookup(u64(best[1], 0), oid)


def tree_records(root_block, resolve):
    """All leaf records of a variable-size tree, child pointers through resolve()."""
    b = blk(root_block)
    if u16(b, 32) & 2:
        yield from node_entries(b)
        return
    for _, v in node_entries(b, 0, 0):
        yield from tree_records(resolve(u64(v, 0)), resolve)


# ---------------------------------------------------------------- container
b0 = blk(0)
desc_blocks, data_blocks = u32(b0, 0x68), u32(b0, 0x6C)
desc_base, data_base = u64(b0, 0x70), u64(b0, 0x78)
sbs = [blk(desc_base + i) for i in range(desc_blocks & 0x7FFFFFFF)]
sb = max((b for b in sbs if b[32:36] == b'NXSB' and fletcher_ok(b)), key=lambda b: u64(b, 16))
N = u64(sb, 0x28)
print(f'== container: {N} blocks of {u32(sb, 0x24)} ({N * u32(sb, 0x24)} bytes), {hdr(sb)}')
print(f'checksum: Fletcher-64 as in apfs_write.rs verifies the superblock: {fletcher_ok(sb)}')
print(f'features {u64(sb, 0x30):#x} ro_compat {u64(sb, 0x38):#x} incompat {u64(sb, 0x40):#x} next_oid {u64(sb, 0x58)} next_xid {u64(sb, 0x60)}')
print(f'desc area base {desc_base} blocks {desc_blocks}; data area base {data_base} blocks {data_blocks}')
print(f'desc next/index/len {u32(sb, 0x80)}/{u32(sb, 0x88)}/{u32(sb, 0x8C)} data next/index/len {u32(sb, 0x84)}/{u32(sb, 0x90)}/{u32(sb, 0x94)}')
print(f'spaceman oid {u64(sb, 0x98)} omap {u64(sb, 0xA0)} reaper oid {u64(sb, 0xA8)} max_fs {u32(sb, 0xB4)} fs oids {[u64(sb, 0xB8 + 8 * i) for i in range(100) if u64(sb, 0xB8 + 8 * i)]}')
print(f'nx_flags {u64(sb, 0x4F0):#x} ephemeral_info {[hex(u64(sb, 0x520 + 8 * i)) for i in range(4)]}')
print(f'block 0 equals the checkpoint superblock outside checksum/counters/flags: {all(b0[i] == sb[i] for i in range(4096) if not (i < 8 or 0x3D8 <= i < 0x4D8 or 0x4F0 <= i < 0x4F8))}')
eph = {}
di, dl = u32(sb, 0x88), u32(sb, 0x8C)
for k in range(dl - 1):
    m = sbs[(di + k) % desc_blocks]
    print(f'checkpoint map {hdr(m)} flags {u32(m, 0x20)} count {u32(m, 0x24)}')
    for j in range(u32(m, 0x24)):
        o = 0x28 + 40 * j
        e = dict(type=u32(m, o), sub=u32(m, o + 4), size=u32(m, o + 8), pad=u32(m, o + 12), fs=u64(m, o + 16), oid=u64(m, o + 24), paddr=u64(m, o + 32))
        eph[e['oid']] = e
        print(f"  mapping type {e['type']:#x} sub {e['sub']:#x} size {e['size']} fs_oid {e['fs']} oid {e['oid']} paddr {e['paddr']} (data index {e['paddr'] - data_base})")

# ---------------------------------------------------------------- space manager
e = eph[u64(sb, 0x98)]
sm = blk(e['paddr'], e['size'] // BS)
print(f'== spaceman {hdr(sm)} size {len(sm)}')
print(f'block_size {u32(sm, 0x20)} blocks_per_chunk {u32(sm, 0x24)} chunks_per_cib {u32(sm, 0x28)} cibs_per_cab {u32(sm, 0x2C)}')
for d in range(2):
    o = 0x30 + 48 * d
    print(f'dev{d}: blocks {u64(sm, o)} chunks {u64(sm, o + 8)} cibs {u32(sm, o + 16)} cabs {u32(sm, o + 20)} free {u64(sm, o + 24)} addr_offset {u32(sm, o + 32)} reserved {u32(sm, o + 36)} {u64(sm, o + 40)}')
ipb, ipsz, ipring = u64(sm, 0x98), u32(sm, 0xA0), u32(sm, 0xA4)
chunks, cibs, cabs = u64(sm, 0x38), u32(sm, 0x40), u32(sm, 0x44)
print(f'flags {u32(sm, 0x90):#x} ip_bm_tx_multiplier {u32(sm, 0x94)} ip_block_count {ipb} (3*(chunks+cibs+cabs) = {3 * (chunks + cibs + cabs)}) ip_bm_size {ipsz} ip_bm_block_count {ipring} ip_bm_base {u64(sm, 0xA8)} ip_base {u64(sm, 0xB0)}')
print(f'fs_reserve block/alloc {u64(sm, 0xB8)}/{u64(sm, 0xC0)}')
for q in range(3):
    o = 0xC8 + 40 * q
    print(f'free queue {q}: count {u64(sm, o)} tree {u64(sm, o + 8)} oldest {u64(sm, o + 16)} node_limit {u16(sm, o + 24)} pad {u16(sm, o + 26)} {u32(sm, o + 28)} {u64(sm, o + 32)}')
xo, bo, fo = u32(sm, 0x144), u32(sm, 0x148), u32(sm, 0x14C)
print(f'ip free head/tail {u16(sm, 0x140)}/{u16(sm, 0x142)} xid_offset {xo} bitmap_offset {bo} free_next_offset {fo} version {u32(sm, 0x150)} struct_size {u32(sm, 0x154)}')
print(f'  ip xids {[u64(sm, xo + 8 * i) for i in range(ipsz)]} ring slots {[u16(sm, bo + 2 * i) for i in range(ipsz)]} free_next {[u16(sm, fo + 2 * i) for i in range(ipring)]}')
print(f'  datazone bytes all zero: {not any(sm[0x158:0x158 + 2 * 8 * 136])}  bytes after the arrays up to the CIB table zero: {not any(sm[fo + 2 * ipring:u32(sm, 0x50)])}')
cib_addrs = [u64(sm, u32(sm, 0x50) + 8 * i) for i in range(cibs)]
print(f'CIB addresses {cib_addrs[:8]}{"..." if cibs > 8 else ""} (ip_base + {[a - u64(sm, 0xB0) for a in cib_addrs[:8]]})')
zero_addr_free = nonzero = 0
ip_used = set(a - u64(sm, 0xB0) for a in cib_addrs)
total_free = 0
for c, a in enumerate(cib_addrs):
    cb = blk(a)
    if c == 0:
        print(f'CIB 0 {hdr(cb)} index {u32(cb, 0x20)} count {u32(cb, 0x24)}')
    for j in range(u32(cb, 0x24)):
        o = 0x28 + 32 * j
        bc, fr, bm = u32(cb, o + 16), u32(cb, o + 20), u64(cb, o + 24)
        total_free += fr & 0xFFFFF
        if bm == 0:
            zero_addr_free += fr == bc
        else:
            ip_used.add(bm - u64(sm, 0xB0))
            bits = blk(bm)
            used = sum(bits[i // 8] >> (i % 8) & 1 for i in range(bc))
            nonzero += 1
            if used + fr != bc:
                print(f'  chunk {c * 126 + j}: bitmap (1 = used, bit i = block ci_addr + i) does not match the free count')
print(f'chunks with a bitmap {nonzero}; without (bitmap addr 0) {zero_addr_free}, all of them completely free; sum of free counts {total_free} = dev0 free {u64(sm, 0x48)}: {total_free == u64(sm, 0x48)}')
ipbm = b''.join(blk(u64(sm, 0xA8) + u16(sm, bo + 2 * i)) for i in range(ipsz))
ip_bits = set(i for i in range(ipb) if ipbm[i // 8] >> (i % 8) & 1)
print(f'IP bitmap marks exactly the CIBs and chunk bitmaps: {ip_bits == ip_used} ({len(ip_bits)} bits, {len(ip_used)} blocks)')
for q in range(2):
    t = u64(sm, 0xC8 + 40 * q + 8)
    if t in eph:
        fb = blk(eph[t]['paddr'])
        print(f'free queue {q} root {hdr(fb)} {node_desc(fb)}')
r = blk(eph[u64(sb, 0xA8)]['paddr'])
print(f'== reaper {hdr(r)} next_reap_id {u64(r, 0x20)} completed {u64(r, 0x28)} head/tail {u64(r, 0x30)}/{u64(r, 0x38)} flags {u32(r, 0x40)} rlcount {u32(r, 0x44)} type {u32(r, 0x48)} size {u32(r, 0x4C)} fs_oid {u64(r, 0x50)} oid {u64(r, 0x58)} xid {u64(r, 0x60)} nrle_flags {u32(r, 0x68)} state_buffer_size {u32(r, 0x6C)}')

# ---------------------------------------------------------------- object maps and volumes
om = blk(u64(sb, 0xA0))
print(f'== container omap {hdr(om)} flags {u32(om, 0x20)} snap_count {u32(om, 0x24)} tree_type {u32(om, 0x28):#x} snapshot_tree_type {u32(om, 0x2C):#x} tree {u64(om, 0x30)} snapshot_tree {u64(om, 0x38)}')
print(f'  root {node_desc(blk(u64(om, 0x30)))}')
for vo in [u64(sb, 0xB8 + 8 * i) for i in range(100) if u64(sb, 0xB8 + 8 * i)]:
    v = blk(omap_lookup(u64(om, 0x30), vo))
    name = v[0x2C0:0x3C0].split(b'\0')[0].decode()
    print(f'== volume {name!r} {hdr(v)} fs_index {u32(v, 0x24)} role {u16(v, 0x3C4):#x}')
    print(f'features {u64(v, 0x28):#x} ro_compat {u64(v, 0x30):#x} incompat {u64(v, 0x38):#x} fs_flags {u64(v, 0x108):#x} unmount {u64(v, 0x40)} reserve/quota {u64(v, 0x48)}/{u64(v, 0x50)}')
    mc = v[0x60:0x74]
    print(f'meta_crypto major {u16(mc, 0)} minor {u16(mc, 2)} flags {u32(mc, 4)} class {u32(mc, 8)} os_version {u32(mc, 12):#x} key_revision {u16(mc, 16)}')
    print(f'tree types root {u32(v, 0x74):#x} extentref {u32(v, 0x78):#x} snapmeta {u32(v, 0x7C):#x} fext {u32(v, 0x410):#x}')
    print(f'next_obj_id {u64(v, 0xB0)} files/dirs/symlinks/other {u64(v, 0xB8)}/{u64(v, 0xC0)}/{u64(v, 0xC8)}/{u64(v, 0xD0)} snapshots {u64(v, 0xD8)} alloc {u64(v, 0x58)} total alloced/freed {u64(v, 0xE0)}/{u64(v, 0xE8)}')
    print(f'next_doc_id {u32(v, 0x3C0)} cloneinfo epoch/xid {u64(v, 0x3D8)}/{u64(v, 0x3E0)} formatted_by {v[0x110:0x130].split(bytes(1))[0]} {u64(v, 0x130)} {u64(v, 0x138)}')
    print(f'tail 0x420.. {[hex(u64(v, o)) for o in range(0x420, 0x478, 8)]} past 0x478 zero: {not any(v[0x478:])}')
    vom = blk(u64(v, 0x80))
    print(f'omap {hdr(vom)} flags {u32(vom, 0x20)} snap_count {u32(vom, 0x24)} tree_type {u32(vom, 0x28):#x} snapshot_tree_type {u32(vom, 0x2C):#x}')
    oroot = u64(vom, 0x30)
    print(f'  omap root {node_desc(blk(oroot))}')
    fsroot = omap_lookup(oroot, u64(v, 0x88))
    print(f'  fs root {hdr(blk(fsroot))} {node_desc(blk(fsroot))}')
    print(f'  extentref root {hdr(blk(u64(v, 0x90)))} {node_desc(blk(u64(v, 0x90)))}')
    print(f'  snapmeta root {hdr(blk(u64(v, 0x98)))} {node_desc(blk(u64(v, 0x98)))}')
    recs = list(tree_records(fsroot, lambda o: omap_lookup(oroot, o)))
    names = {}
    used_hdr = used_vals = 0
    for k, val in recs:
        h = u64(k, 0)
        oid, ty = h & ((1 << 60) - 1), h >> 60
        if ty == 9:
            nm = k[12:].split(b'\0')[0].decode() if len(k) > 12 else '?'
            names[u64(val, 0)] = (oid, nm, u16(val, 16))
    for k, val in recs:
        h = u64(k, 0)
        oid, ty = h & ((1 << 60) - 1), h >> 60
        if ty == 3:
            n = u16(val, 92) if len(val) > 92 else 0
            xf = [(val[96 + 4 * i], val[97 + 4 * i], u16(val, 98 + 4 * i)) for i in range(n)]
            data = sum((s + 7) // 8 * 8 for _, _, s in xf)
            if n:
                used_vals += u16(val, 94) == data
                used_hdr += u16(val, 94) == data + 4 * n
            nm = names.get(oid, (None, None, None))[1]
            if oid < 16 or nm in ('f-small', 'link-short', 'f-4k', 'f-comp', 'sub', 'f-hard'):
                print(f'  inode {oid} {nm!r} parent {u64(val, 0)} private {u64(val, 8)} flags {u64(val, 48):#x} nlink {u32(val, 56)} class {u32(val, 60)} bsd {u32(val, 68):#x} uid/gid {u32(val, 72)}/{u32(val, 76)} mode {u16(val, 80):o} uncompressed {u64(val, 84)} xfields {xf}')
        elif ty == 4:
            nm = k[10:].split(b'\0')[0].decode()
            fl = u16(val, 0)
            s = f'  xattr on {oid} {nm!r} flags {fl:#x} len {u16(val, 2)}'
            if fl & 1:
                sid = u64(val, 4)
                own = [r for r in recs if u64(r[0], 0) & ((1 << 60) - 1) == sid]
                s += f' stream id {sid}: records of that id {[u64(r[0], 0) >> 60 for r in own]}'
                ex = [r for r in own if u64(r[0], 0) >> 60 == 8]
                for kk, vv in ex:
                    for pk, pv in tree_records(u64(v, 0x90), lambda o: o):
                        p0, pl = u64(pk, 0) & ((1 << 60) - 1), u64(pv, 0) & ((1 << 60) - 1)
                        if p0 <= u64(vv, 8) < p0 + pl:
                            s += f'; extent at {u64(vv, 8)} phys-ext owner {u64(pv, 8)} refcnt {u32(pv, 16)} kind {u64(pv, 0) >> 60}'
            print(s)
        elif ty == 5:
            print(f'  sibling link of {oid}: {val.hex()}')
        elif ty == 12:
            print(f'  sibling map {oid}: {val.hex()}')
    print(f'  inodes with xfields: xf_used_data = padded values only {used_vals}, = values + headers {used_hdr}')
    for ino in (2, 3):
        if ino in names:
            print(f'  inode {ino} is named {names[ino][1]!r} in directory {names[ino][0]}')
