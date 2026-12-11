#!/usr/bin/env python3
"""Read and fix the owner/group of inodes in a raw (unmounted) APFS container file. Pure stdlib.

usage: apfs_chown.py dump  IMAGE [--role N]             print "path<TAB>uid<TAB>gid<TAB>mode" for every entry, sorted
       apfs_chown.py chown IMAGE [--role N] PATH=UID:GID ...

Why it exists: mk_helper_mac.sh edits the install helper's APFS volume through a normal macOS mount, and without root
a mount can't honour ownership: files created through it are stored as the mounting user (501:20). The helper boots
as root and launchd wants root-owned plists, so after the volume is unmounted this rewrites the owner/group fields of
exactly the inodes named on the command line. Nothing else is touched: the value of an inode record has a fixed
layout (owner at +72, group at +76), so the record keeps its size and only the checksum of its b-tree leaf block
(fletcher-64, first 8 bytes of the block) is recomputed.

IMAGE must be a raw container (`anathema-media basesystem-extract` output), not attached or mounted. ROLE picks the
volume (default 1, "macOS Base System"). The latest checkpoint is used, the volume must have no snapshots.
"""
import mmap
import struct
import sys

T_INODE = 3
T_DREC = 9
M64 = (1 << 60) - 1


def u16(b, o):
    return struct.unpack_from('<H', b, o)[0]


def u32(b, o):
    return struct.unpack_from('<I', b, o)[0]


def u64(b, o):
    return struct.unpack_from('<Q', b, o)[0]


def fletcher64(blk):
    """Checksum of an APFS object block (obj_phys_t.o_cksum covers bytes 8..end)."""
    mod = 0xFFFFFFFF
    words = struct.unpack_from('<%dI' % ((len(blk) - 8) // 4), blk, 8)
    lo = hi = 0
    for w in words:
        lo += w
        hi += lo
    lo %= mod
    hi %= mod
    c1 = mod - ((lo + hi) % mod)
    c2 = mod - ((lo + c1) % mod)
    return (c2 << 32) | c1


class Apfs:
    def __init__(self, path, write):
        self.f = open(path, 'r+b' if write else 'rb')
        self.m = mmap.mmap(self.f.fileno(), 0, access=mmap.ACCESS_WRITE if write else mmap.ACCESS_READ)
        if self.m[32:36] != b'NXSB':
            sys.exit(f'{path}: no APFS container (no NXSB at block 0)')
        self.bs = u32(self.m, 36)
        first = self.blk(0)
        desc_blocks, desc_base = u32(first, 104), u64(first, 112)
        if desc_base >> 63:
            sys.exit('non-contiguous checkpoint descriptor area')
        best = None
        for i in range(desc_blocks):
            b = self.blk(desc_base + i)
            if b[32:36] == b'NXSB' and u32(b, 24) & 0xFFFF == 1 and u64(b, 0) == fletcher64(b):
                if best is None or u64(b, 16) > best[0]:
                    best = (u64(b, 16), b)
        if best is None:
            sys.exit('no valid container superblock in the checkpoint area')
        self.xid, sb = best
        self.omap = self.omap_entries(u64(self.blk(u64(sb, 160)), 48))
        self.fs_oids = [o for o in struct.unpack_from('<100Q', sb, 184)[:u32(sb, 180)] if o]

    def blk(self, addr):
        return bytes(self.m[addr * self.bs:(addr + 1) * self.bs])

    def node(self, b):
        """(is_leaf, [(key, value, value offset in the block)]) of a b-tree node block."""
        flags, n = u16(b, 32), u32(b, 36)
        toc = 56 + u16(b, 40)
        kstart = toc + u16(b, 42)
        vend = len(b) - (40 if flags & 1 else 0)
        leaf = bool(flags & 2)
        if flags & 1:
            ks, vs = u32(b, len(b) - 40 + 8), u32(b, len(b) - 40 + 12)
        else:
            ks = vs = 0
        out = []
        for i in range(n):
            if flags & 4:
                ko, vo = u16(b, toc + i * 4), u16(b, toc + i * 4 + 2)
                out.append((b[kstart + ko:kstart + ko + (ks or 16)], vend - vo, vs or 16))
            else:
                ko, kl, vo, vl = struct.unpack_from('<4H', b, toc + i * 8)
                out.append((b[kstart + ko:kstart + ko + kl], vend - vo, vl))
        return leaf, flags & 1, out

    def omap_entries(self, tree_root):
        """{oid: [(xid, paddr, deleted)]} of an object map b-tree (16 byte keys, 16 byte values)."""
        res = {}
        stack = [tree_root]
        ks = vs = 16
        while stack:
            b = self.blk(stack.pop())
            if u16(b, 32) & 1:
                ks, vs = u32(b, len(b) - 40 + 8), u32(b, len(b) - 40 + 12)
            leaf, _root, ents = self.node(b)
            for k, vo, vl in ents:
                if leaf:
                    res.setdefault(u64(k, 0), []).append((u64(k, 8), u64(b, vo + 8), u32(b, vo) & 1))
                else:
                    stack.append(u64(b, vo))
        return res

    @staticmethod
    def lookup(omap, oid, xid):
        best = None
        for x, paddr, deleted in omap.get(oid, []):
            if x <= xid and (best is None or x > best[0]):
                best = (x, paddr, deleted)
        return None if best is None or best[2] else best[1]

    def volume(self, role):
        for oid in self.fs_oids:
            paddr = self.lookup(self.omap, oid, self.xid)
            sb = self.blk(paddr)
            if sb[32:36] != b'APSB':
                sys.exit(f'volume object {oid}: no APSB at block {paddr}')
            if u16(sb, 964) == role:
                if self.snapshots(u64(sb, 152)):
                    sys.exit('the volume has snapshots; refusing to patch live inodes')
                return sb
        sys.exit(f'no volume with role {role}')

    def snapshots(self, tree_root):
        """Number of snapshot records (key type 1) in the volume's snapshot metadata tree (a physical b-tree)."""
        n = 0
        stack = [tree_root] if tree_root else []
        while stack:
            b = self.blk(stack.pop())
            leaf, _root, ents = self.node(b)
            for k, vo, vl in ents:
                if leaf:
                    n += u64(k, 0) >> 60 == 1
                else:
                    stack.append(u64(b, vo))
        return n

    def walk(self, sb):
        """Yield (key, paddr of the leaf block, absolute offset of the value, value length) of the volume's fs tree."""
        vomap = self.omap_entries(u64(self.blk(u64(sb, 128)), 48))
        vxid = u64(sb, 16)
        root = self.lookup(vomap, u64(sb, 136), vxid)
        rb = self.blk(root)
        if u32(rb, len(rb) - 40) & 0x10:
            sys.exit('physical fs tree: not supported')
        stack = [root]
        while stack:
            paddr = stack.pop()
            b = self.blk(paddr)
            leaf, _root, ents = self.node(b)
            if leaf:
                for k, vo, vl in ents:
                    yield k, paddr, vo, vl, b
            else:
                kids = []
                for k, vo, vl in ents:
                    c = self.lookup(vomap, u64(b, vo), vxid)
                    if c is None:
                        sys.exit(f'fs tree node {u64(b, vo)} missing from the omap')
                    kids.append(c)
                stack.extend(reversed(kids))

    def index(self, role):
        """(dirents {parent: [(name, id)]}, inodes {id: (uid, gid, mode, leaf paddr, value offset in block)})."""
        sb = self.volume(role)
        dirs, inodes = {}, {}
        for k, paddr, vo, vl, b in self.walk(sb):
            oid, ty = u64(k, 0) & M64, u64(k, 0) >> 60
            if ty == T_INODE:
                inodes[oid] = (u32(b, vo + 72), u32(b, vo + 76), u16(b, vo + 80), paddr, vo)
            elif ty == T_DREC:
                hashed = u32(k, 8) & 0x3FF
                if 12 + hashed == len(k):
                    name = k[12:12 + hashed]
                else:
                    name = k[10:10 + u16(k, 8)]
                dirs.setdefault(oid, []).append((name.split(b'\0')[0].decode('utf-8', 'replace'), u64(b, vo)))
        return dirs, inodes

    def paths(self, dirs):
        """Yield (path, inode id) for every directory entry, depth first."""
        stack = [('', 2)]
        while stack:
            d, i = stack.pop()
            for name, cid in dirs.get(i, []):
                yield f'{d}/{name}', cid
                if cid in dirs:
                    stack.append((f'{d}/{name}', cid))

    def set_owner(self, paddr, vo, uid, gid):
        b = bytearray(self.blk(paddr))
        struct.pack_into('<II', b, vo + 72, uid, gid)
        struct.pack_into('<Q', b, 0, fletcher64(b))
        self.m[paddr * self.bs:(paddr + 1) * self.bs] = bytes(b)

    def flush(self):
        self.m.flush()


def main():
    a = sys.argv[1:]
    if len(a) < 2 or a[0] not in ('dump', 'chown'):
        sys.exit(__doc__)
    cmd, image, rest = a[0], a[1], a[2:]
    role = 1
    if rest[:1] == ['--role']:
        role, rest = int(rest[1]), rest[2:]
    fs = Apfs(image, cmd == 'chown')
    dirs, inodes = fs.index(role)
    if cmd == 'dump':
        for path, cid in sorted(fs.paths(dirs)):
            uid, gid, mode, _p, _o = inodes[cid]
            print(f'{path}\t{uid}\t{gid}\t{mode:o}')
        return
    want = {}
    for s in rest:
        path, _, ug = s.rpartition('=')
        uid, _, gid = ug.partition(':')
        want[path] = (int(uid), int(gid))
    found = {}
    for path, cid in fs.paths(dirs):
        if path in want:
            found[path] = cid
    missing = [p for p in want if p not in found]
    if missing:
        sys.exit('not in the volume: ' + ' '.join(missing))
    for path, (uid, gid) in want.items():
        old_uid, old_gid, mode, paddr, vo = inodes[found[path]]
        if (old_uid, old_gid) != (uid, gid):
            fs.set_owner(paddr, vo, uid, gid)
        print(f'apfs_chown: {path} {old_uid}:{old_gid} -> {uid}:{gid} (mode {mode:o})')
    fs.flush()


if __name__ == '__main__':
    main()
