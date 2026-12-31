# Offline APFS editor (`apfs-edit`)

`crates/anathema-media/src/apfs_edit/` changes an existing APFS container on Linux, without booting macOS: replace
a file's contents or create one, make a directory or symlink, rename or move, remove a file, symlink or empty
directory, change mode, owner, BSD flags or times, set or remove an xattr. It is meant for fixes to a VM disk or a
stick container and, as a library, for an updater that replaces system files. Everything not listed under
"Verification" is **not verified**.

    anathema-media apfs-edit IMAGE[@BYTES|@pN] [--volume NAME|ROLE] [--dry-run] [OP ...]
      (no OP)                         list volumes and whether they can be edited
      stat PATH | ls DIR | get PATH --out FILE                      read only
      put PATH --from FILE [ATTRS]                                   replace contents, or create
      mkdir PATH [ATTRS]
      symlink PATH TARGET [ATTRS]
      mv FROM TO                                                     rename or move; TO must not exist
      rm PATH
      chflags FLAGS PATH
      chmod OCTAL PATH
      chown UID:GID PATH
      xattr set PATH NAME (--value TEXT | --hex HEX | --from FILE)
      xattr rm PATH NAME

`ATTRS` is `[--mode OCTAL] [--owner UID:GID] [--flags FLAGS] [--mtime NS] [--crtime NS]`.

`IMAGE` is a raw image: the container itself, a GPT disk with one APFS partition, `IMAGE@BYTES` (container offset)
or `IMAGE@pN` (GPT partition N). A qcow2 disk can be edited through `qemu-storage-daemon --export
type=fuse,...,writable=on` (see "Verification"). All OPs of one call are one transaction. `--dry-run` rehearses the
transaction, prints what it would change, and writes nothing.

## Transactions from code

`apfs_edit::transaction(image, volume, dry_run, fault, ops)` is the way to use the editor for anything large. It calls
`ops` twice: first on the image opened read-only, up to and including the commit, then for real. The rehearsal reads
no file data and writes nothing, so every refusal, a full container, a quota and space reserved for other volumes are
found before the first write. `ops` must do the same both times. After any failed operation an `Editor` refuses to
commit.

File data is streamed (`put_path`, `put_from`) through one 8 MiB buffer straight to blocks the latest checkpoint has
free; `DATA_IN_FLIGHT_MAX` (64 MiB) is the limit, watched by `tests/apfs_edit_memory.rs`. Only metadata is held until
the commit. Blocks freed by a transaction are not reused by it, so it needs the whole size of the new files free.

Example (the boot test below):

    anathema-media apfs-edit part.raw --volume M27 \
        put /Library/Preferences/com.apple.loginwindow.plist --from noauto.plist rm /etc/kcpassword

Paths start at the volume root. Symlinks in the middle of a path are followed (`/etc` is a link to `private/etc`),
a symlink as the last component is not. On a case-insensitive volume an existing name matches in any case.

## What it refuses

- A container that was not cleanly unmounted: block 0 must equal the latest valid checkpoint superblock apart from
  the checksum, `nx_counters` and `nx_flags` (that is exactly how a 27.3 guest left it after `shutdown -h now`:
  only the checksum and `nx_counters[0]` differed), and no newer damaged checkpoint may exist. Boot the system and
  shut it down cleanly first.
- Fusion containers, read-only-compatible or unknown incompatible container features, a container being shrunk, a
  reaper with pending work, containers that need chunk-info address blocks (above about 8 TiB), block sizes other
  than 4096.
- Volumes that are encrypted, sealed (signed system volumes), have snapshots or snapshot metadata, a pending revert,
  an encryption change, root-from-snapshot, or incompatible features other than case/normalization insensitivity.
- Replacing or removing shared (cloned) extents or a data stream with more than one reference (renaming such a file
  works), removing a file with hard links (renaming and replacing it work, all names see the new contents), anything
  in or of a directory that keeps directory statistics, setting xattrs over 3804 bytes, the file-system-owned xattrs
  (`com.apple.decmpfs`, `com.apple.ResourceFork`, `com.apple.fs.*`), special inodes (below 16) and APFS-private
  inodes. Creating names on a case-sensitive but normalization-insensitive volume (another hash variant) is refused;
  editing existing names there works.
- Anything on an inode it does not know: unknown inode or file flags, extended fields or directory-record fields, sync
  roots, truncation in progress, firmlinks and dataless files. Volumes with read-only compatible features.
- `chflags` of the compressed, tracked, firmlink and dataless bits, which describe state kept elsewhere.
- A rename over an existing entry (a change of case only is allowed), and a directory into itself.

`put` on a decmpfs-compressed file stores the new contents uncompressed: the decmpfs and resource-fork xattrs are
removed and `UF_COMPRESSED` / `INODE_HAS_UNCOMPRESSED_SIZE` are cleared.

## How a transaction is written

Apple's "Apple File System Reference" (2020-06-22) is the specification. Items it leaves open were settled by
black-box observation of Apple-written containers and by testing (see "Provenance").

1. **Open.** Find the latest checkpoint superblock in the descriptor area whose checksum is valid and whose
   checkpoint-map blocks and ephemeral objects are all valid ("Mounting an Apple File System Partition"). The new
   transaction is `nx_next_xid`.
2. **B-trees** (`btree.rs`). Nodes are read on demand and kept decoded once touched; edits change records in memory.
   Separator keys of index nodes always equal their child's first key. At commit every touched node is encoded
   into a **newly allocated block** (a node that grew is split into balanced pieces, an emptied non-root node is
   dropped, a root that no longer fits moves its records into new children and stays on top), and the old block is
   freed. Untouched subtrees keep their blocks. Encoded nodes are packed: keys from the front, values from the back,
   one free gap, empty free lists, the table of contents sized as Apple's nodes are (multiples of 8 entries for
   variable-size nodes, the full preallocated table for fixed-size ones), keys and values 8-byte aligned unless the
   tree has `BTREE_KV_NONALIGNED`.
3. **Object maps.** The FS tree is virtual: a rewritten node keeps its oid, gets the entry `(oid, new xid)` and
   loses its old `(oid, old xid)` entry; new nodes take oids from `nx_next_oid`. Apple's own volumes without
   snapshots have exactly one entry per oid (32453 entries, none with a second xid, on the 27.3 VM's main volume).
   The volume omap tree, the extent-reference tree and the container omap tree are physical and copied the same
   way; the omap objects and the volume superblock (virtual, through the container omap) are copied to new blocks.
4. **Space manager** (`spaceman.rs`). Blocks are allocated first-fit from chunks with free blocks, only among blocks
   free in the *old* bitmaps; blocks freed by the transaction are released at commit and never reused by it. Every
   changed chunk bitmap and every changed chunk-info block (CIB) goes to a new internal-pool (IP) block, chunk infos
   get the new xid, and each changed IP bitmap block goes to the free-list head of the IP bitmap ring with the
   replaced ring slot appended at the tail (Apple's 27.3 containers show this ring state). The free queues are not
   used: freed blocks are cleared in the new bitmaps directly, and the existing free-queue trees are carried over
   unchanged.
5. **Checkpoint** (`ckpt.rs`). Every ephemeral object of the old checkpoint (space manager, reaper, free-queue nodes)
   is rewritten with the new xid into the checkpoint data area right after the old checkpoint; checkpoint-map
   blocks and the new container superblock follow in the descriptor area. Neither range may overlap the latest
   checkpoint.
6. **Write order.** All new blocks, flush; ephemeral objects and checkpoint map, flush; container superblock, flush;
   block 0, flush. Until the superblock is complete the latest valid checkpoint is still the old one, and nothing it
   uses has been overwritten. After the superblock but before block 0 the edit is complete but the container is
   reported as not cleanly unmounted (as after any crash): this editor refuses it until macOS has mounted and
   unmounted it.
   Block 0 is rewritten so that only its first 512 bytes change: macOS 27.3 does not mount a container whose block 0
   fails its checksum (seen with a half-written block 0), and a disk that writes sectors whole cannot produce that.

Volume superblock bookkeeping: file/directory/symlink counts, `apfs_next_obj_id`, `apfs_fs_alloc_count`
(every block allocated minus every block freed for the volume, except the volume superblock itself),
`apfs_total_blocks_alloced/freed` (**data blocks only**, see below), `apfs_last_mod_time`, `apfs_unmount_time`
(the edit is a whole mount-change-unmount cycle), a new `apfs_modified_by[0]` entry "anathema-media apfs-edit"
with the new xid (older entries shift down), `apfs_cloneinfo_xid` moved to the new xid only if it was current
before (the edit never clones), and the doc-id / fixup xids at 0x420 / 0x460 (below).

New inodes: `private_id` = inode number, all four times now, `INODE_NO_RSRC_FORK`, the parent's
`INODE_SNAPSHOT_COW_EXEMPTION`, protection class 0, owner 0 and the parent directory's group unless `--owner` is
given, mode 0644 / 0755 unless `--mode`, a NAME xfield (flags `XF_DO_NOT_COPY`), and with data a DSTREAM xfield
(flags `XF_SYSTEM_FIELD`), a DSTREAM_ID record (refcount 1), one file extent and one extent-reference record
(kind NEW, refcount 1, owner = the inode) per contiguous run. A file Apple's driver created in the 27.3 guest
(`com.apple.loginwindow.plist`) carries exactly these fields.

### Allocation counts and the 0x420 / 0x460 stamps

- On every volume Apple's driver wrote in the 27.3 VM (VM, AnxData, Update, Preboot after Apple's mounts),
  `apfs_fs_alloc_count` equals the sum of the node counts of the FS, extent-reference, volume-omap and
  snapshot-metadata trees (plus doc-id and clone-group trees when present) + 1 + `total_blocks_alloced -
  total_blocks_freed`, with no remainder. The kernel's mount-time check logs exactly these terms
  (`sanity_check_alloced_blocks: ... udata: N fs_alloc_count A != count C`). So the lifetime totals count data
  blocks only. apfs-edit adds only data blocks to them, and re-bases `total_blocks_alloced` when the sum does not
  hold before the edit (volumes from our writer before it was fixed). After an edit the sum holds (checked after
  every test transaction, and on the VM's main volume).
- Apple's driver stores the transaction xid at 0x420 (doc-id index) and 0x460 (fixups) with every volume superblock
  write: on all Apple-written superblocks seen, 0x420 = 0x460 = `o_xid`. When an edit left them behind, the next
  boot logged `doc-id index is stale (apfs_doc_id_index_xid 1852, expected xid 1853)` and `clear_invalid_fixups:
  set apfs_fixup_flags to 0`, i.e. a background rebuild, not an error. apfs-edit stamps both with the new xid when
  they were current before, unless the edit removed an inode with a document id (0x420 stays stale) or touched a
  cloned or purgeable inode (0x460 stays stale), so Apple then repairs that state itself.

## Verification

Black-box checkers: `apfsck` (apfsprogs) and `apfs-fuse` are **run**, never read; macOS's own `fsck_apfs` and
kernel run in a 27.3 guest.

- `tests/apfs_edit.rs` (`cargo test -p anathema-media --test apfs_edit`; set `APFSCK=` and `APFS_FUSE=` to the
  binaries, otherwise those checks are skipped):
  - single edits, and three seeds x 25 random transactions of 1-6 operations each (create, replace, remove files;
    mkdir, rmdir; chmod; chown; xattr set/remove; sizes 0 to 70000 bytes; Unicode and case variants), each
    transaction followed by `apfsck -cw` (exit 0), a full read-back through our reader (paths, contents, modes,
    owners, xattrs) and the allocation-count sum; every eighth also through `apfs-fuse` (contents, modes, owners);
  - 1200 files created in one transaction (leaf, index and omap splits), then most files removed (nodes empty out);
  - a crash injected after every single block write of a commit, and as a torn half-block write at every point: the
    image opens at the old checkpoint, passes `apfsck -cw` and reads back unchanged; once the new superblock is
    complete the new state is valid (`apfsck -w`) and reported unclean until block 0 is written;
  - dry run (image hash unchanged), refusals, and replacing a decmpfs-compressed file.
  - `apfsck -u` additionally reports "Defragmentation: not supported" on these images, as it does on unedited ones.
- `tests/apfs_edit_update.rs`: random sequences with fixed seeds (create, replace with mode/owner/flags/mtime,
  mkdir, symlink, hard link, rename and move including case changes, remove, chflags, chmod, chown, xattrs) against a
  model that tracks hard links, link counts and parents; a cut after every single block write of a transaction,
  data blocks included, clean and torn several ways; refusals leave the image byte for byte; with `--ignored`, one
  transaction with 6,000 file operations and 5.7 GB of new data across two chunk-info blocks.
- **macOS 27.3 on the images of those tests:** `fsck_apfs -n` on every distinct cut image, each then mounted read-only
  and compared: every one showed exactly the old or exactly the new tree. `fsck_apfs -n` passed the random-sequence
  images and the large transaction.
- `tests/apfs_edit_survey.rs` (ignored; `APFS_OBS_IMAGE`, `APFS_OBS_VOLUME`) counts what would be refused on a volume
  macOS has used.
- **27.3 guest, Apple's checker on our raw output:** two writer images edited by apfs-edit (one with three
  transactions using every operation, one with 900 creations and 600 removals across splits) were attached
  read-only to a 27.3 VM (hashes unchanged afterwards): `fsck_apfs -n` exit 0, "The container ... appears to be
  OK"; the kernel mounted the edited checkpoints with no warning.
- **Boot test** (reflink copy of a 27.3 desktop VM disk, `clean-27-3`; never an image anyone else uses):
  1. boot, `shutdown -h now` inside the guest: block 0 xid = latest checkpoint xid (1852);
  2. offline, through a `qemu-storage-daemon` FUSE export of the APFS partition: `put` loginwindow.plist without
     `autoLoginUser`, `rm /etc/kcpassword`; both readers (ours and apfs-fuse) see the new file byte for byte and no
     kcpassword;
  3. boot: the login window with a password prompt, no Dock; `/etc/kcpassword` absent, `defaults` finds no
     `autoLoginUser`; the kernel mounted the new checkpoint (`best xid 1853`); `fsck_apfs -n -l` on the live
     container: every volume and the container "appear to be OK";
  4. clean shutdown, offline: the original plist and kcpassword (0600, 0:0) put back; boot: the autologin desktop;
  5. the whole off/on cycle again with the final code (xids 2087 and 2122): login window, then desktop, and no
     doc-id, fixup or allocation-count message in the kernel log.
- `apfsck` cannot judge that VM disk: on the untouched Apple-written container it already stops with "wrong type
  for purgeable dentry" (an Apple feature it does not model). Apple's `fsck_apfs` and the boots are the check there.

Not verified: booting a volume after a large update, sectors that are written in part, block sizes other than 4096,
containers above 8 TiB, volumes in a volume group (inode numbers are
taken from `apfs_next_obj_id` as on any volume), Linux kernel drivers mounting edited images, editing a container
on real hardware.

## Provenance

- Structures, field offsets, flags and algorithms: Apple File System Reference (2020-06-22), sections Objects,
  Mounting an Apple File System Partition, nx_superblock_t, checkpoint_map_phys_t, Object Maps, apfs_superblock_t,
  B-Trees, File-System Objects, Data Streams, Extended Fields, Space Manager, Reaper.
- Where the reference is silent (space-manager semantics, the IP bitmap ring, checkpoint layout rules, B-tree
  table-of-contents sizes, omap entry replacement, volume superblock bytes 0x420-0x477, the allocation-count sum):
  black-box observation of Apple-written containers (the 27.3 VM disk before and after Apple's own transactions),
  confirmed by the tests above. Questions the reference left open were answered by a separate team that read the
  GPL implementations, as facts only (no code); each such fact used here was then checked by our own black-box
  tests (apfsck acceptance, Apple's `fsck_apfs`, the 27.3 kernel's log), as noted in the sections above.
- No GPL code was read by the author or copied.
