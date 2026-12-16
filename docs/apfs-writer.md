# APFS container writer (`apfs-mkfs`)

`crates/anathema-media/src/apfs_write.rs` builds a fresh, single-volume APFS container from a file tree on any host, with
no macOS involved. It replaces `diskutil eraseDisk` plus the untar/apply steps that used to run inside a macOS guest.
This note is for reviewers: the on-disk formats the writer produces, the decisions behind them, what is deliberately
missing, and how it was checked. Everything not listed under "Verification" is **not verified**.

CLI: `anathema-media apfs-mkfs OUT --blocks N --name M27 --uuid U [--from-dir DIR [--owner U:G|keep] [--meta meta.json] | --demo]`.
The output is a sparse file (only written blocks take space).

## Where the layout comes from

- A reference image: an APFS volume formatted by Apple's `newfs_apfs` and filled by the install steps, known to boot
  macOS 27.3. It was only read (through `qemu-nbd -r`), never modified, and no data from it is in this repository.
- `apfsprogs` (`apfsck`, `mkapfs`, commit `b9c4cb4`) for the field tables and as the strict acceptance test.
- The Apple File System Reference for field names. `mkapfs` output differs from Apple's in several places
  (see "Differences from mkapfs"); where the two differ we follow the reference image, because that layout is known to boot.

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

The tables are pinned to **Unicode 10**, because that is where Apple's tables and `apfsck` end. Applying newer
folds (Georgian Mtavruli, Latin Extended-D, Garay, Kirat Rai ...) would store hashes the system rejects.
`src/apfs_unicode.rs` is generated by `tools/gen_apfs_unicode.py` from `UnicodeData.txt` and `CaseFolding.txt` of
Unicode 10.0.0 (no `apfsprogs` code or GPL tables are copied). `unicode-normalization` is a dev-dependency only, used by
tests as an oracle for the decomposition.

Sort order of FS-tree keys: (object id, record type, number, name), where number is `name_len_and_hash & ~0x3FF` for
dir records and the logical address for file extents; names compare with `strcmp`. Within one id: inode, xattr,
dstream-id, extent, dir records.

## Decisions

1. **Streaming build.** The tree is walked breadth-first; inode numbers are assigned in that order. Because a
   directory's records carry its own id, everything arrives in key order, so the FS tree, the extent-ref tree and the
   volume omap are built bottom-up without sorting; order is asserted on insert (`internal: tree records out of order`).
   Memory is the work queue only (about 350 B per pending entry); 474701 inodes took 5.8 s and 173 MB peak (release).
2. **Reference constants over `mkapfs` formulas** for N = 8861686 (200/19472 checkpoint blocks, Apple object-id order,
   versioned spaceman, feature bits), since they are known to boot.
3. **One transaction, xid 1.** There is no allocator with frees and no free-queue entries; the writer only creates fresh images.
4. **Output is sparse**; all-zero data blocks are not written.
5. **Owner 0:0 by default** (`--owner keep` keeps host ids); modes and times come from the host, special files
   (sockets, fifos, devices) are skipped and reported. Per-path overrides (uid, gid, mode, xattrs, decmpfs,
   uncompressed size, resource fork) come from a `meta.json` sidecar, because Linux cannot read Apple xattrs.
6. **No `enableOwnership` equivalent.** Nothing on disk changes with it in the reference; ownership is stored in the inodes anyway.

## Differences from mkapfs

`mkapfs` produces valid empty containers (checked at 36297465856 B) but uses an unversioned spaceman, feature flags 0,
checkpoint areas of 189/19216 blocks, different object ids (FS root 1027, queues 1028/1029) and ends the volume
superblock at 0x454. It also builds no files, xattrs, extents, extent-ref records, multi-level trees, or bitmaps beyond
the first blocks, which is most of the writer.

## Not built

Encryption, sealed volumes and integrity metadata, snapshots, reading or modifying an existing container
(no allocator with frees), more than one volume, volume groups and roles, Fusion and tier 2, the CAB level (needed above
507 CIBs, about 8 TiB), real hardlinks (sibling link/map records: hardlinks are stored as independent copies, as in the
reference; the CLI counts them), clones, directory stats, document ids, purgeable files, compression (only stored,
never produced), block sizes other than 4096, multiple extents per file, sparse holes as `phys = 0` extents (zero
blocks are simply not written but counted as data).

## Verification

Strict `apfsck` (`$APFSCK` or `apfsck` on PATH; tests skip the check without it):

- unit tests and an adversarial suite (`tests/apfs_write_adversarial.rs`): container sizes (including 4194304 blocks =
  2 CIBs and 8861686), fuzzed trees, Unicode folding, bad inputs; every image goes through `apfsck` and is read back with
  `apfs.rs`. Heavy cases are `#[ignore]`: `cargo test --release --test apfs_write_adversarial -- --include-ignored`.
- `apfsck` returns 0 on trees of 45k, 40k and 475k inodes and on the full-size container.
- Name hash: all 460547 names of the reference image, all 273 code points where full folding differs from NFD+lowercase
  (except those that hang `apfsck`, below), and a sweep of every scalar value below U+100000.
- macOS 27 guest (throw-away disks): `fsck_apfs -n` reports "appears to be OK", the volume mounts, content, hashes,
  xattrs, setuid bits and a decompressed file read back identically. xid 1 is accepted.
- Boot: a container built this way boots macOS 27.3 to the desktop in QEMU (see below). **Not tested on hardware.**
- Linux mounting with `linux-apfs-rw`: **not tested.**

Known `apfsck` limits, not worked around: it hangs on characters whose folded decomposition has a starter behind a mark
(U+1F80..U+1FAF), and it maps plane 16 to the lower 20 bits in its trie search, so private-use names there are rejected.

## Known gaps

- The kernel logs `sanity_check_alloced_blocks: fs_alloc_count mismatch (7275693 != count 32662)` on mount. It is only a
  warning and the system boots; the cause is **not understood**. (The reference also counts data blocks in
  `apfs_fs_alloc_count` and logs nothing.)
- Hardlinks are copies, so they cost disk space (33281 links in the 27.3 tree).
- Unknown meaning of volume superblock bytes `0x460`/`0x468` and of `doc_id_index_flags`; they are copied from the reference.
- `apfsck` rejects the reference's own two inodes with only `HAS_UNCOMPRESSED_SIZE` set (`0x40000`); the writer never emits that.
- A hand-made resource fork in the type-4 layout passes `apfsck` and our reader but macOS refuses to read it; callers must
  provide real forks (type 8 from a real compressed file decompresses correctly).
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
