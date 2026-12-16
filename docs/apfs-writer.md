# APFS container writer (`apfs-mkfs`)

`crates/anathema-media/src/apfs_write.rs` builds a fresh, single-volume APFS container from a file tree on any host, with
no macOS involved. It replaces `diskutil eraseDisk` plus the untar/apply steps that used to run inside a macOS guest.
This note is for reviewers: the on-disk formats the writer produces, the decisions behind them, what is deliberately
missing, and how it was checked. Everything not listed under "Verification" is **not verified**.

CLI: `anathema-media apfs-mkfs OUT --blocks N --name M27 --uuid U [--from-dir DIR [--owner U:G|keep] [--meta meta.json] | --demo]`.
The output is a sparse file (only written blocks take space).

## Where the layout comes from

- **Apple File System Reference** (2020-06-22): structures, field offsets, flags and constants. Where it gives a
  structure but no semantics or values (the space manager, the reaper, B-tree footers per tree, the volume superblock
  past 0x420), or where Apple's containers differ from its text, the writer follows **black-box observation of
  Apple-made containers** (see "Provenance" for each item):
  - the reference image: an APFS container that Apple's installer tools formatted and filled, known to boot
    macOS 27.3 (8861686 blocks). Only read, never modified; no data from it is in this repository;
  - seven containers that `newfs_apfs` (3288.60.11) wrote in a macOS 27.3 guest, at 64 MiB, 128 MiB, 900 MiB, 1 GiB,
    3 GiB, 20 GiB and 36297465856 bytes, one of them filled by the guest with files, a hard link, symlinks, small and
    stream xattrs and names with post-Unicode-10 case pairs;
  - the 27.3 VM disk after macOS's own transactions (volumes Apple created there: VM, AnxData, Update).
  `tools/apfs_observe.py IMAGE` prints every value below for any container, so each observation can be repeated.
- **Behaviour in a 27.3 guest**: which names fold together, Apple's `fsck_apfs` on writer images, the kernel's mount log.
- `apfsck` (apfsprogs) and `apfs-fuse` are used **only as black-box acceptance checkers** (run, not read).
- Questions the reference left open were also answered, as facts only, by a separate team that read the GPL
  implementations and Apple's kext. Everything the writer relies on from those answers was then checked by the
  observations and tests listed under "Provenance".

## Container size and layout

The reference disk has a GPT (ESP + APFS partition); the APFS container is **N = 8861686 blocks** of 4096 B
(36297465856 B), not the whole disk. The writer takes `--blocks N` and works for any N; the formulas below are
evaluated for N = 8861686.

| Quantity | Formula | N = 8861686 |
|---|---|---|
| blocks per chunk | `8 * 4096` | 32768 |
| chunk_count | `ceil(N / 32768)` | 271 |
| chunks per CIB | `(4096 - 40) / 32` | 126 |
| cib_count | `ceil(chunk_count / 126)` | 3 |
| cab_count | `ceil(cib_count / 507)`, 1 becomes 0 | 0 |
| ip_blocks (internal pool) | `3 * (chunk_count + cib_count + cab_count)` | 822 |
| ip_bm_size / ip_bm_block_count | `ceil(ip_blocks / 32768)` / `16 * ip_bm_size` | 1 / 16 |
| checkpoint descriptor / data blocks | Apple constants for this size | 200 / 19472 |
| ip_bm_base / ip_base / ip_end | `1+200+19472` / `+16` / `ip_base+ip_blocks` | 19673 / 19689 / 20511 |
| max_file_systems | `min(100, ceil(N*4096 / 512 MiB))` | 68 |
| IP free-queue node limit | `3 * (chunk_count + 751) / 1127 - 1` | 1 |
| main free-queue node limit | `N<0x40000: 1+(N-1)/4544`; `<0x100000: 116+(N-261281)/2272`; else 512 | 512 |

Small containers use `desc_blocks = clamp(N/1024, 8, 200)` and `data_blocks = clamp(N/16, 64, 19472)`.

Block order: 0 NXSB copy (written last, so an interrupted run never looks valid), 1 checkpoint map, 2 NXSB, then the
reserved descriptor and data rings; data ring holds spaceman, reaper and the two free-queue roots; then the IP bitmap
ring, the internal pool (chunk bitmaps, then CIBs), and from `ip_end` on a bump allocator in write order: container
omap (2 blocks), volume superblock, volume omap, extent-ref, snapshot-meta and FS-tree nodes, file data. Chunk 0's
bitmap is therefore a pure bit prefix. Object ids follow Apple's order: 1024 spaceman, 1025 reaper, 1026 volume
superblock, 1027 IP free queue, 1028 FS-tree root (virtual), 1029 main free queue.

## Objects

All fields little-endian; every object starts with `obj_phys` (checksum, oid, xid, type, subtype).
Checksum is Fletcher-64 over bytes 8..end.

- **Container superblock**: `nx_features = 0x1` (DEFRAG), incompat `0x2` (VERSION2), `ephemeral_info[0] = (8<<32)|(4<<16)|1`,
  one volume in `fs_oid[0] = 1026`, `xp_desc_len = 2`, `xp_data_len = xp_data_next = spaceman blocks + 3`.
- **Space manager**: versioned layout (`sm_flags = 1`, `sm_struct_size = 2520`, IP fields behind it, CIB address table at
  `sm_dev[0].addr_offset`). CIBs hold 32-byte chunk infos; bitmap blocks have no object header (bit i = block
  `ci_addr + i`, 1 = used); chunks that are completely free have `ci_bitmap_addr = 0`. Invariant:
  `sm_dev.free_count == sum(ci_free_count)`.
- **Reaper, free queues**: reaper empty (`next_reap_id = 1`, flag BHM); both free-queue trees are empty fixed-size roots.
- **Omaps**: container omap (flag MANUALLY_MANAGED) with one entry 1026 to the volume superblock; volume omap with one
  entry per FS-tree node. Both physical B-trees, flags `0x12`. Fixed-size leaf: key 16 B, value 16 B; index nodes have 8-byte values.
- **B-tree nodes**: 56-byte header, table of contents, keys, free space, values growing from the end, 40-byte info
  footer in the root. `apfsck` requires `table_space.len == 4 * ((4096-56)/(key+val+4))` for fixed trees, computed
  **without** the footer (otherwise "node is not sane").
- **Volume superblock**: case-insensitive (`0x1`, not normalization-insensitive), features `0x6`, role 0, no volume
  group, unencrypted, unsealed; tail fields behind the documented end (`0x460`/`0x468`) mirror the reference
  (meaning unknown). The volume UUID is chosen by the caller, which removes the old "ask diskutil for the UUID" step.
- **FS tree** (virtual, variable-size keys): INODE 3, XATTR 4, DSTREAM_ID 6, FILE_EXTENT 8, DIR_REC 9. Extent-ref tree: one
  EXTENT record (kind NEW, refcnt 1) per file extent. Snapshot-meta tree empty.
  Files: `nlink = 1`; directories: `nchildren`; symlinks: `S_IFLNK` plus xattr `com.apple.fs.symlink` (flags 6,
  target + NUL; targets of 3804 bytes or more become stream xattrs with flags 5).
  Only inodes 2 (root) and 3 (private-dir) are special; user ids start at 16. The root is `0:0`, mode 0755.
- **Resource forks / decmpfs**: the caller supplies `com.apple.decmpfs`, an optional resource-fork stream and the
  uncompressed size; the writer stores them (inode `0x40000 | 0x4000/0x8000`, `bsd_flags 0x20`) without checking the
  compressed content. Stream xattrs get their own id and **no** DSTREAM_ID record (otherwise `apfsck`: "xattrs can't be cloned").

## Name hash and key order

Dir-record keys are hashed: `(crc32c & 0x3FFFFF) << 10 | name_len` (length includes the NUL), crc32c with Castagnoli
polynomial, init `0xFFFFFFFF`, no final inversion, over every code point of the **folded** name as u32 LE.
Folded name = per character NFD decomposition, then full case folding (CaseFolding.txt statuses C+F: sharp s to `ss`,
final sigma, long s, ligatures, Cherokee, U+0345 ...; the result is not decomposed again), then combining marks
ordered by canonical combining class. Names are 1..255 UTF-8 bytes; names that fold equal collide and abort the build.

The tables are **Unicode 17**, the version macOS 27.3 uses: in a 27.3 guest, case pairs added in Unicode 11 to 17
(U+1C90/U+10D0 Georgian Mtavruli, U+A7C2/U+A7C3, U+A7C7/U+A7C8, U+2C2F/U+2C5F, U+10570/U+10597, U+10D50/U+10D70 Garay,
U+A7CB/U+0264, U+A7DC/U+019B, U+A7CE/U+A7CF, U+A7D2/U+A7D3, U+16EA0/U+16EBB) each name one file, and names with code
points first assigned in Unicode 18 are refused (EILSEQ). So are all other code points unassigned in Unicode 17,
noncharacters included (U+0378, U+FFFF, U+FDD0, U+10FFFF), while private use (U+E000, U+F0000) and tag characters
(U+E0001) are accepted; the writer refuses exactly the unassigned ones (`ASSIGNED`). The decompositions are Unicode 17
as well: U+11938 (Unicode 13) and U+16D68 (Unicode 16) name the same file as their decomposed forms. The hashes the
guest stored match these tables for all 128 names of the filled `newfs_apfs` volume (Unicode 10 tables got the two
post-10 names wrong) and for all 482940 names on the 27.3 VM disk's main volume (`apple_name_hashes` in
`tests/apfs_edit.rs`, `APFS_OBS_IMAGE` / `APFS_OBS_VOLUME`). An earlier version pinned the tables to Unicode 10;
that was wrong for 27.3, and only invisible because no name in the 27.3 tree uses those characters.
`src/apfs_unicode.rs` is generated by `tools/gen_apfs_unicode.py` from `UnicodeData.txt` and `CaseFolding.txt` of
Unicode 17.0.0. `unicode-normalization` is a dev-dependency only, used by tests as an oracle for the decomposition.

Sort order of FS-tree keys: (object id, record type, number, name), where number is `name_len_and_hash & ~0x3FF` for
dir records and the logical address for file extents; names compare with `strcmp`. Within one id: inode, xattr,
dstream-id, extent, dir records.

## Provenance

REF = Apple File System Reference (2020-06-22), section named. OBS = observed on Apple-made containers (see "Where
the layout comes from"; `tools/apfs_observe.py`). TEST = behaviour checked in a 27.3 guest or by our tests. Items the
reference states plainly (field offsets of documented structures, object types, flag values, key layouts) are REF and
not repeated here.

| Item | Writer | Source |
|---|---|---|
| Checksum | Fletcher-64 over bytes 8.., two 32-bit sums modulo 2^32-1 | REF names it; OBS: verifies every Apple object read (all `newfs_apfs` containers, the VM disk) |
| Object ids | spaceman 1024, reaper 1025, volume 1026, free queues 1027/1029, FS root 1028 | OBS (`newfs_apfs`, reference image) |
| Container features | 0x1 (DEFRAG), incompat 0x2 | OBS reference image (`newfs_apfs`: 0, both accepted) |
| Checkpoint areas | base 1; 200/19472 blocks at the reference size; own clamps otherwise | OBS (table above); own sizes accepted by `fsck_apfs` (TEST) |
| Checkpoint content | spaceman, reaper, IP queue root, main queue root, contiguous from the data index; one map block, then the superblock | OBS (every `newfs_apfs` checkpoint) |
| `ephemeral_info[0]` | `(min << 32) \| (4 << 16) \| 1`, min = 8 from 128 MiB, else the main queue limit | REF formula; OBS at 64 MiB (4) and exactly 128 MiB (8) |
| `max_file_systems` | ceil(size / 512 MiB) | REF; OBS at 7 sizes |
| Block 0 | byte copy of the checkpoint superblock | REF (a copy); OBS: after a clean 27.3 shutdown block 0 differs only in checksum and `nx_counters[0]` |
| Space manager | versioned (flags 1, version 1, struct 2520), 32768 blocks/chunk, 126 chunks/CIB, 507 CIBs/CAB, ring = 16 x IP bitmap blocks, IP = 3 x (chunks + CIBs + CABs), arrays at 2520/2528/2536, CIB table at 2568, tier-2 offset = CIB table + 8 x CIBs | OBS at 7 sizes (`layout_matches_newfs_apfs`) |
| Chunk bitmaps | headerless, bit i = block `ci_addr + i`, 1 = used; no bitmap (`ci_bitmap_addr` 0) for completely free chunks | OBS: every Apple chunk bitmap matches its free count; 23 bitmap-less chunks on the 3 GiB container, all free |
| IP bitmap | headerless; marks CIBs and chunk bitmaps (and blocks waiting in the IP free queue) | OBS: 2 + 18 queued = 20 bits on the 3 GiB container |
| Free-queue limits | main: `N<0x40000: 1+(N-1)/4544`, `<0x100000: 116+(N-261281)/2272`, else 512; IP: `3(c+751)/1127-1` | OBS at 7 sizes (all three main ranges; IP 1 throughout, the "2 becomes 3" case is unobserved) |
| Free-queue roots | ephemeral fixed-size roots, key 16 / value 8, footer flags 0xE, TOC 576 | OBS |
| Reaper | `next_reap_id` 1, flags 1, state buffer 4096 - 112 | OBS |
| B-tree footers | omap 0x12, FS tree 0x42, extent-ref and snap-meta 0x52; key/value sizes 16/16 for omap, 0/0 otherwise | OBS |
| B-tree TOC | fixed-size nodes: all `(4096-56)/(k+v+4)` entries (448 leaf, 576 index); variable: multiples of 8 entries | REF (Apple preallocates fixed TOCs, grows by 8); OBS sizes |
| Index keys | each separator equals its child's first key | OBS (all separators on the filled `newfs_apfs` volume) |
| Object maps | container omap MANUALLY_MANAGED, volume omaps 0; snapshot tree type PHYSICAL\|BTREE even without one | OBS |
| Volume superblock | features 0x6 (reference image; `newfs_apfs` 0x2), meta-crypto major 5 / class F / revision 1, tree types, fext tree type set, `cloneinfo_id_epoch` 16, `cloneinfo_xid` = xid, `next_doc_id` 3 | OBS (`newfs_apfs` also stores its OS version in meta-crypto; 0 is accepted) |
| Superblock tail | 0x420 = 0x460 = xid, 0x428 = 0x10, 0x42C = 0x450 = 2, 0x468 = 0xC, zero past 0x477 | OBS; meanings from the kext analysis, TEST: stale values make the kernel rebuild/re-run (log) |
| `apfs_fs_alloc_count` | node counts of the volume's trees + 1 (omap object) + data blocks; `total_blocks_alloced` = data blocks | OBS formula on four Apple volumes; TEST: kernel mount check silent |
| Special inodes | 2 named "root" (in 1), 3 "private-dir" mode 0644, both `INODE_NO_RSRC_FORK` | REF numbers; OBS names, modes, flags |
| Inodes | `INODE_NO_RSRC_FORK`, protection class 0 on unencrypted volumes, NAME xfield (flags `DO_NOT_COPY`) on every inode, DSTREAM xfield flags `SYSTEM_FIELD` | OBS (files macOS created) |
| `xf_used_data` | padded value bytes only, without the `x_field_t` headers | OBS on every Apple inode (the REF text says otherwise) |
| Symlinks | target in `com.apple.fs.symlink`, flags EMBEDDED\|FS_OWNED (6), also for a 1000-byte target | OBS |
| Stream xattrs | own object id from `apfs_next_obj_id`, extents keyed by it, extent-ref owner = that id, no DSTREAM_ID record | OBS (Apple sets an undocumented flag 0x10 as well, the writer does not; macOS reads the writer's streams) |
| Extent-ref records | one per extent, kind NEW, refcount 1, owner = the stream | REF + OBS |
| Name hash | REF algorithm; NFD + full case folding, Unicode 17 tables; hash before name in key order | REF + OBS/TEST (see "Name hash") |

## Decisions

1. **Streaming build.** The tree is walked breadth-first; inode numbers are assigned in that order. Because a
   directory's records carry its own id, everything arrives in key order, so the FS tree, the extent-ref tree and the
   volume omap are built bottom-up without sorting; order is asserted on insert (`internal: tree records out of order`).
   Memory is the work queue only (about 350 B per pending entry); 474701 inodes took 5.8 s and 173 MB peak (release).
2. **Apple's values** for N = 8861686 (200/19472 checkpoint blocks, Apple object-id order, versioned spaceman,
   feature bits): `newfs_apfs` chooses exactly this layout at that size, and the reference image boots.
3. **One transaction, xid 1.** There is no allocator with frees and no free-queue entries; the writer only creates fresh images.
4. **Output is sparse**; all-zero data blocks are not written.
5. **Owner 0:0 by default** (`--owner keep` keeps host ids); modes and times come from the host, special files
   (sockets, fifos, devices) are skipped and reported. Per-path overrides (uid, gid, mode, xattrs, decmpfs,
   uncompressed size, resource fork) come from a `meta.json` sidecar, because Linux cannot read Apple xattrs.
6. **No `enableOwnership` equivalent.** Nothing on disk changes with it in the reference; ownership is stored in the inodes anyway.

## Compared with Apple's `newfs_apfs`

Observed on the seven containers `newfs_apfs` wrote in a 27.3 guest (`tools/apfs_observe.py`):

| size (blocks) | desc / data blocks (Apple) | writer | main / IP free-queue limit | max_fs | `ephemeral_info[0]` min |
|---|---|---|---|---|---|
| 16384 (64 MiB) | 8 / 160 | 16 / 1024 | 4 / 1 | 1 | 4 |
| 32768 (128 MiB) | 8 / 304 | 32 / 2048 | 8 / 1 | 1 | 8 |
| 230400 | 12 / 732 | 200 / 14400 | 51 / 1 | 2 | 8 |
| 262144 (1 GiB) | 16 / 992 | 200 / 16384 | 116 / 1 | 2 | 8 |
| 786432 (3 GiB) | 36 / 2940 | 200 / 19472 | 347 / 1 | 6 | 8 |
| 5242880 (20 GiB) | 128 / 12304 | 200 / 19472 | 512 / 1 | 40 | 8 |
| 8861686 | 200 / 19472 | 200 / 19472 | 512 / 1 | 68 | 8 |

Free-queue limits, `max_fs`, `ephemeral_info`, the internal-pool size (`3 x (chunks + CIBs)`: 6, 6, 27, 27, 75, 486,
822) and the IP/ring placement agree with the writer at every size. The checkpoint-area sizes agree at the reference
size only. Apple's formula for other sizes is unknown, and the writer's clamps are its own choice. Writer containers of
32768 and 65536 blocks were attached read-only to a 27.3 guest: `fsck_apfs -n` reported "appears to be OK" and they
mounted without kernel warnings. Apple's `newfs_apfs` also sets container features 0 and volume features 0x2, where
the reference image (made by the installer) has 0x1 and 0x6; the writer follows the reference image.

## Not built

Encryption, sealed volumes and integrity metadata, snapshots, reading or modifying an existing container
(no allocator with frees), more than one volume, volume groups and roles, Fusion and tier 2, the CAB level (needed above
507 CIBs, about 8 TiB), real hardlinks (sibling link/map records: hardlinks are stored as independent copies, as in the
reference; the CLI counts them), clones, directory stats, document ids, purgeable files, compression (only stored,
never produced), block sizes other than 4096, multiple extents per file, sparse holes as `phys = 0` extents (zero
blocks are simply not written but counted as data).

## Verification

Strict `apfsck` as a black-box checker (`$APFSCK` or `apfsck` on PATH; tests skip the check without it):

- unit tests and an adversarial suite (`tests/apfs_write_adversarial.rs`): container sizes (including 4194304 blocks =
  2 CIBs and 8861686), fuzzed trees, Unicode folding, bad inputs; every image goes through `apfsck` and is read back with
  `apfs.rs`. Heavy cases are `#[ignore]`: `cargo test --release --test apfs_write_adversarial -- --include-ignored`.
- `apfsck` returns 0 on trees of 45k, 40k and 475k inodes and on the full-size container.
- Name hash: the stored hashes of all 482940 names on the 27.3 VM disk's main volume (most written by the writer, the
  rest by macOS) and of 128 names macOS created on a `newfs_apfs` volume, including the post-Unicode-10 case pairs.
- macOS 27 guest (throw-away disks): `fsck_apfs -n` reports "appears to be OK", the volume mounts, content, hashes,
  xattrs, setuid bits and a decompressed file read back identically. xid 1 is accepted.
- Boot: a container built this way boots macOS 27.3 to the desktop in QEMU (see below). **Not tested on hardware.**
- Linux mounting with `linux-apfs-rw`: **not tested.**

Known `apfsck` limits, not worked around: it hangs on characters whose folded decomposition has a starter behind a mark
(U+1F80..U+1FAF), and it maps plane 16 to the lower 20 bits in its trie search, so private-use names there are rejected. It also folds with Unicode 10
tables, so it rejects names whose folding changed after Unicode 10 even though macOS 27.3 accepts them.

## Known gaps

- Fixed: the kernel logged `sanity_check_alloced_blocks: fs_alloc_count mismatch (7275693 != count 32662)` at every
  mount. On volumes Apple wrote, `apfs_fs_alloc_count` = node counts of the FS, extent-ref, volume-omap and
  snapshot-meta trees + 1 + (`apfs_total_blocks_alloced` - `apfs_total_blocks_freed`), exactly (four 27.3 volumes);
  the kernel's log line prints these terms. The writer left the totals at 0; it now stores its data blocks in
  `apfs_total_blocks_alloced`, and writer volumes mount without the warning.
- Hardlinks are copies, so they cost disk space (33281 links in the 27.3 tree).
- Volume superblock bytes 0x420-0x477 are doc-id index, clone-group and fixup state (from a clean-room analysis of
  Apple's kext, given as facts). The writer writes `newfs_apfs`'s values: 0x420 = 0x460 = the xid, 0x428 = 0x10,
  0x42C = 0x450 = 2, 0x468 = 0xC, nothing past 0x477. When 0x420/0x460 do not match the superblock's xid, the 27.3
  kernel logs a doc-id index rebuild and a fixup reset (seen), so both must carry the xid.
- `apfsck` rejects the reference's own two inodes with only `HAS_UNCOMPRESSED_SIZE` set (`0x40000`); the writer never emits that.
- A hand-made resource fork in the type-4 layout passes `apfsck` and our reader but macOS refuses to read it; callers must
  provide real forks (type 8 from a real compressed file decompresses correctly).
- `apfsck` reports every type 8 (LZVN) fork as "Resource compressed file: block metadata is too big.": its
  `compress.c` reads each non-LZBITMAP fork as a classic resource fork with a big-endian header, which type 8 forks do
  not have (macOS's own type 8 files would be flagged the same way). The core's compression (`compress.rs`, which
  writes type 8 like macOS) checks its images with `apfsck` and allows exactly that report; the same tree uncompressed
  must pass clean, and every compressed file is read back and compared.
- Files larger than 2^56 bytes, a full-size build on a second machine and the first-mount behaviour of other macOS versions are untested.

## Host-side apply (`m27-untar`, `m27-apply`)

The steps that `guest/apply.sh`, `inst.sh` and `prep_target.sh` ran inside a macOS guest are plain file edits and are
done on the host instead:

- `m27-untar TAR|- --out DIR [--meta meta.json]` unpacks ustar/pax/GNU tars as an unprivileged user. Files are
  stored at least 0600 and directories 0700 on the host; the real mode and any owner other than `0:0` go to `meta.json`.
  Hardlinks become copies.
- `m27-apply TREE --payload DIR [--meta meta.json] [--donor-dslocal DIR] [--uuid U] [--creation-time SECS] [--autologin]`
  installs the patched dyld caches and stand-in binaries, applies the `.off` renames and removals, writes the local
  user and admin-group records, the shadow hash (PBKDF2-HMAC-SHA512, 45454 iterations) that the login window checks
  the typed password against, the launchd and preference plists, and strips `_PanicOnCrash`. **Autologin is off by
  default**: shipped builds stop at the login window. `--autologin` (or `M27_AUTOLOGIN=1` in the environment) is for
  test machines only and adds `autoLoginUser`, `/etc/kcpassword` (from `creds/kcpassword`) and
  `autoLoginUserScreenLocked=false`; without it a stale `autoLoginUser` or `kcpassword` in the tree is removed. Binary and XML plists are read and written by `plist_io.rs`
  (no extra dependency).
- `nbd:SOCK@OFFSET` is accepted wherever an image path is (read-only NBD client, `nbd.rs`), so the reference image can
  be inspected with `qemu-nbd -r` without mounting.

Checks: unit tests (shadow hash from a stored salt, tree edits); two more compare against a finished pipeline work directory (`M27_WORK`: payload cache patch bytes, `kcpassword`) and are skipped without it. With a reference image,
`M27_REF=nbd:SOCK@OFFSET M27_TREE=... M27_META=... cargo test -p anathema-media --test m27_apply_ref` compares the
applied tree with it (plists semantically, binaries byte for byte, owners and modes); the test is skipped when
the variables are not set. The reference image is an autologin build (it has `kcpassword` and `autoLoginUser`), so the tree has to be applied with `--autologin`. Result on the author's run: 920 comparisons equal, 0 differences, with one known exception
(`com.apple.CoreDisplay.plist`: `useIOP` differs, not investigated).

Not replaced: generating the patched dyld caches (`gen_cache.py`, `resign_cache.py`) and ad-hoc code signing
(`m27aot --sign`) remain Python/Rust steps earlier in the pipeline; whether amfid accepts the signatures is only
visible in a boot. dslocal `config/KerberosKDC.plist` and `config/shadowhash.plist` are not in the tars; without
`--donor-dslocal` they are missing, and the system still booted to the desktop (that test build had autologin). No Apple files are in this repository.

## Windows

`anathema-media` (writer, `m27-untar`, `m27-apply`, NBD reader) builds for `x86_64-pc-windows-gnu`; the differences are
portability only, Unix behaviour is unchanged:

- `DirTree` (`--from-dir`) works everywhere. Windows has no modes or owners, so files get 0644, directories 0755, owner
  `0:0`; real modes come from `meta.json`.
- `m27-untar` on Windows records every mode in `meta.json` and creates symlinks with `symlink_file`, which needs
  Developer Mode or administrator rights (otherwise a clear error rather than a silently lost link). Symlinks to
  directories are created as file symlinks; whether NTFS resolves them as folders is not checked (the writer only reads the target text).
- The NBD client also takes `nbd:tcp:HOST:PORT[@OFFSET]` (`qemu-nbd -r -b 127.0.0.1 -p PORT image`); unix sockets stay Unix-only.
- `apfs-mkfs` marks the output sparse with `fsutil sparse setflag` (otherwise NTFS may allocate the full container) and
  only warns if that fails.
- The adversarial and reference tests are `#![cfg(unix)]` (they need `apfsck`, `qemu-nbd` and Unix permissions).

Checked: `cargo build -p anathema-media --target x86_64-pc-windows-gnu` and `cargo test ... --no-run` succeed; under
Wine, `apfs-mkfs --demo`, `--from-dir` (with `--meta`), `m27-untar` and `fsls nbd:tcp:...` ran and the images pass
`apfsck`. **Wine is not Windows**: no NTFS, no `fsutil`. Not checked on real Windows: NTFS sparse files, symlink rights,
paths over 260 characters (the tree has 254180 files), and names that differ only by case. The shell pipeline steps
are bash/Python and do not run without WSL; writing the container directly to a physical drive is not built.
