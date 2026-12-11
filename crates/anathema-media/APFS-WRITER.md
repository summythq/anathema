# APFS image writer (`apfs-mkimage`)

`anathema-media apfs-mkimage` builds a fresh APFS container from a directory
tree plus an ownership manifest, in pure Rust. It runs on Linux and Windows
as a normal user, so the installers no longer need a macOS guest in KVM just
to create APFS and write the root with the right ownership (pipeline steps 80
and 90).

```
anathema-media apfs-mkimage <tree> <manifest.jsonl|-> <out.img>
    [--size 40G]          container size (default: content + 20% + 256 MiB)
    [--uuid UUID]         volume UUID, the value for boot-uuid= (default: random)
    [--name M27]          volume name
    [--role none|system|data]   volume role (default none, like diskutil eraseDisk)
    [--case-sensitive 1]  default is case-insensitive, like the r273 target
    [--container-only 1]  write a bare container instead of a GPT disk
```

The volume UUID is printed on stdout. By default the output is a GPT disk
image: a protective MBR, a GPT with one APFS partition (type
`7C3457EF-0000-11AA-AA11-00306543ECAC`) at byte offset 1 MiB, and the backup
GPT at the end. With `--container-only 1` it is the bare container. Write that
to an existing partition, or wrap it yourself.

The inverse is `anathema-media apfs-export <image> <outdir> <manifest.jsonl>`.
It dumps any APFS volume (GPT disk or bare container) to a tree plus a
manifest in the same format.

## What the r273 boot needs

The loader does not read APFS. It copies `boot-uuid=` from `xargs.txt` into
`/chosen/boot-uuid`, and the kernel roots on the APFS volume whose
`apfs_vol_uuid` (volume superblock offset 240) matches. The r273 target is one
case-insensitive, unencrypted volume named `M27` with no role, made by
`diskutil eraseDisk APFS M27 GPT`. No volume group, no Data volume and no
firmlinks are involved. `apfs-mkimage` writes exactly that shape. Pass
`--uuid` with the UUID the stick's `xargs.txt` already carries, or put the
printed UUID into `xargs.txt` (`70-stick-portable.sh --set-uuid`).

## Manifest

JSON lines, one object per path. Two key spellings are accepted, and later
lines for the same path win field by field, so `cat base.jsonl apply.jsonl`
works:

| field | short | long (root-apply) | meaning |
|---|---|---|---|
| path | `p` | `path` | inside the volume. `/usr/bin/x`, `usr/bin/x` and `./usr/bin/x` are the same path. `""` or `/` is the root |
| uid, gid | `u`, `g` | `uid`, `gid` | numeric owner |
| mode | `m` | `mode` | permission bits incl. setuid/setgid/sticky, decimal |
| BSD flags | `fl` | `flags` | `st_flags`, e.g. `SF_RESTRICTED` 0x80000 |
| type | `t` | | `d f l c b p s`. Needed only for entries that are not in the tree |
| symlink target | `l` | | overrides `readlink`, needed on Windows |
| hard link | `h` | | path of another entry this one is a hard link to |
| device | `rd` | | `rdev` of `c`/`b` nodes |
| times | `mt ct bt at` | | APFS nanoseconds. `mt` alone sets all four |
| xattrs | `x` | | `{name: base64}`, replaces the entry's xattrs |

Lines in the older `path<TAB>uid<TAB>gid<TAB>octal-mode` format
(`apfs_chown.py`) are read too.

Rules:
- A path in the tree but in no manifest line gets uid 0, gid 0, and its mode
  from the tree (0755 for dirs, 0644 otherwise on Windows). Ownership is never
  taken from the build host.
- A manifest line for a path missing from the tree creates the entry when it
  has a type (`d`, `l` with `l`, `c`/`b`/`p`/`s`, or `h`). Without a type it
  is ignored, because root-apply lists paths it later moved.
- File contents always come from the tree. Hard links are found by
  `(dev, inode)` on Unix, or with `h`.
- Compressed files: the tree holds the plain bytes, so a file whose manifest
  has `UF_COMPRESSED` or a `com.apple.decmpfs` xattr is stored decompressed.
  The flag, `com.apple.decmpfs` and `com.apple.ResourceFork` are dropped. The
  volume ends up larger than one written by `ditto --hfsCompression`, and
  works the same.
- Names must be UTF-8, at most 255 bytes. Two names in one directory that are
  equal after case folding and NFD are rejected on a case-insensitive volume.

## On-disk layout

Everything is written in a single transaction (xid 1, `next_xid` 2), the way
a freshly formatted container looks. Allocation is a bump allocator, so the
used blocks are exactly `[0, end)`:

1. block 0: container superblock (`NXSB`, `NX_INCOMPAT_VERSION2`)
2. checkpoint descriptor area: checkpoint map, then the superblock copy
   (`xp_desc_len` 2)
3. checkpoint data area: reaper, space manager, and the empty internal-pool
   and main free-queue trees (ephemeral objects 1024..1028)
4. container object map and its one-leaf tree (volume oid 1026 → superblock)
5. space manager internal pool: 16 internal-pool bitmap blocks per bitmap
   block, then `3 × (chunks + CIBs + CABs)` pool blocks. These hold the chunk
   bitmaps of the used chunks, the chunk-info blocks and the CABs
6. the volume: superblock (`APSB`), volume omap object, empty snapshot
   metadata tree, file data, fs tree (virtual nodes, oids from 1029), extent
   reference tree (physical), volume omap tree (physical, fixed 16/16 records)

B-trees are built bottom-up from sorted records. Variable-size nodes use a
table of contents in multiples of 8 entries. Fixed-size nodes use
`(4096 − 56) / (k + v + 4)` entries, where `v` is 8 in index nodes: that gives
112 entries for omap leaves and 144 for omap index nodes, the same as newfs.
The `btree_info` flags match newfs_apfs: fs tree `0x42`, extent-ref and
snapshot trees `0x52`, omap `0x12`, free queues `0xe`. Space-manager offsets
also match newfs: version 1, `struct_size` 2520, ip arrays from `0x9d8`.
Free-queue node limits use the formulas fsck checks.

The fs tree record types written are inode (3), xattr (4), sibling link (5),
dstream id (6), file extent (8), dir record (9, hashed keys) and sibling map
(12). Every inode carries its name xfield, plus a dstream xfield when it has
data. Sparse files get `INODE_IS_SPARSE` with a sparse-bytes xfield.
Resource-fork, security-xattr and Finder-info inode flags follow the xattrs.
Holes are explicit extents with physical block 0. A run of at least 16
all-zero blocks (64 KiB) becomes a hole. Xattrs over 3804 bytes go to their
own data stream. Hard links use sibling link and map records, with the
lowest sibling id as the primary link. Name hashes are CRC-32C over the
NFD-normalized (and case-folded) UTF-32 name, low 22 bits.

Not supported, by design: encryption, snapshots, sealing, volume groups and
firmlinks, more than one volume, Fusion, and keeping decmpfs compression.

## Verification

- `cargo test -p anathema-media --test apfs_write` writes an image (bare and
  GPT) and reads every feature back with the crate's own reader.
- macOS: `hdiutil attach -imagekey diskimage-class=CRawDiskImage -nomount out.img`,
  then `fsck_apfs -n -S /dev/diskNs1` on the `Apple_APFS` partition. It must
  end with "appears to be OK" for the volume and the container.
- linux-apfs `apfsck` (from apfsprogs) on the bare container also passes. It
  is stricter than Apple's fsck about counters and flags.
- The r273 boot test is in `tools/m27/r273/pipeline/README-portable.md`
  ("APFS image writer").
