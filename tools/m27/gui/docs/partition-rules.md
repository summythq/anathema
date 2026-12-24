# Which places on a drive may be offered

One set of rules for every Anathema installer that can go next to another system. The graphical installer has them in
`installer/src/offer.rs`, with tests; a change there is a change here. "Section" here means a partition; the screens say "partition" and "empty space".

All of it is built in the graphical installer. Points taken over from the rules of #400 (m1guelkx) are marked (#400).

## 1. The drive

Nothing is offered next to what is on a drive unless all of this holds:

- It is inside the PC: NVMe or SATA. Not USB, not a card reader, not a hot-plug bay marked removable.
- It isn't a member of a group: a RAID of the PC's firmware (Intel, AMD, the DDF format and others), Linux RAID, Storage
  Spaces, a Windows dynamic disk, bcache, an LVM group, ZFS pool or Btrfs over several drives, a Fusion Drive (`group.rs`).
  Such a drive isn't offered as a whole either. When its table is for a larger drive, it is one half of a striped RAID, and
  every other drive in the PC that holds something unrecognised is refused with it.
- No unfinished installation of Anathema is on it: "Start over" comes first. One of its three partitions left alone is never
  taken for empty.
- It isn't the drive the running installer, or the system it runs in, was started from.
- It can be written to, has 512-byte logical sectors, and has a serial number no other attached drive has
  (`Disk::twin`; such a drive inside the PC can still be erased as a whole).
- Nothing on it is mounted, used as swap, or held by another device (LUKS, LVM, RAID). Judged by what a program sees
  now. An installer that runs inside Linux or Windows has the running system on such a drive: it needs an exception of
  its own for that (named in its own document), and then judges each section by "in use" instead of the whole drive.
- It has a GPT: both copies whole and equal, 128 entries of 128 bytes, a protective MBR with exactly one entry, of type EE, that
  begins at sector 1 (no hybrid MBR; without that entry no system sees the table at all), every entry inside the usable range, no two overlapping. A table that fails is refused, never repaired.
  One exception: a power cut in the middle of a change of Anathema's own (see 6).

When another drive in the PC has the same drive id in its table, it is a copy of this one: the screen says so, with the end
of both serial numbers, on the drive's card and in every question about it.

## 2. Never offered and never deleted, whatever is in it

- Every type that isn't on this list (#400). An unknown type is refused, not allowed with a warning:
  Windows data `EBD0A0A2-…`; Linux file system `0FC63DAF-…`, root (x86-64) `4F68BCE3-…`, /usr `8484680C-…`, /home
  `933AC7E1-…`, /srv `3B8F8425-…`, /var `4D21B016-…`, swap `0657FD6D-…`, LVM `E6D6D379-…`, LUKS `CA7D7CCB-…`, dm-crypt
  `7FFEC5C9-…`; Mac OS Extended `48465300-…`; APFS `7C3457EF-…`.
  So the EFI system partition, Microsoft reserved, Windows recovery, BIOS boot, the extended boot loader partition, Windows
  dynamic disks, Storage Spaces, Linux RAID and ZFS are never touched.
- By mark: any section with the GPT attribute "required by the platform" (bit 0). PC makers set it on their own recovery
  and diagnostic sections.
- By content: a FAT file system with an `EFI` folder, or one that can't be read to its end, whatever its type says.
- The section the installer itself runs from.

## 3. The room

The minimum comes from one place, `offer::need_beside()` (`installer/src/model.rs` has the sizes behind it). Don't write
the number down anywhere else: it is going down. A place is cut to whole MiB on both sides before it is measured, and
ends where the table's own header says that the usable range does.

## 4. Offered as it is

- Free space of the minimum size or more. Nothing is deleted.
- A section of the minimum size or more, not named in 2, that looks empty: no known signature, and the first MiB, the last
  MiB and sixteen places between read as zeros. That is only the quick first look, for the list. When it is the one that
  was picked, every byte of it is read (#400), with progress on the screen, while the drive is held and before the first
  write. One byte that isn't zero, or a read that fails, ends the installation there, with nothing changed.

What may be chosen before the person has chosen anything: free space, and the whole of a drive that holds nothing at all
(no table, no sections, zeros where it was looked at). Erasing a drive that holds anything, and replacing a section, even
one that looks empty, start out unticked, and the installation can't go on until the person ticks something. A choice is
dropped, not carried over, when the drive it was made for is another one or changed since.

## 5. Offered after a warning: deleting or replacing a section that isn't empty

Any section not named in 2 may be marked for deletion. Free space and marked sections that touch become one place, and 3
applies to the place that results.

- The question names the drive (size, maker, end of the serial number), every section that goes (name, what is on it,
  size) and every section that stays.
- The person types a word to confirm. A click or Return is not enough.
- One more warning, in its own words, when a section to be deleted is locked (BitLocker, LUKS) or holds something that
  isn't recognised: nobody can say what is lost.
- Something that isn't recognised can be deleted with that warning; #400 refuses it. Refusing would leave only two ways:
  erase the whole drive here, which costs more, or delete the section with another program that asks nothing. A damaged
  file system, or one from a system we don't know, is the usual case, and its owner knows what it was. Its type still has
  to be on the list in 2.
- When a Windows of the PC is only sleeping (Fast Startup, seen by `hiberfil.sys` in an NTFS volume, `ntfs.rs`) and stays,
  nothing it may have open is deleted, on any drive: NTFS, ReFS, exFAT, FAT and BitLocker, also not by erasing a whole drive.
  When it wakes it writes to what it remembers, which may be macOS by then. The screen says how to shut it down for real.
  Space that was empty before may be used, with a word about it. Whether a Windows behind BitLocker sleeps can't be seen: then
  the question says to make sure.
- Every marked section has to be part of the place. One that something else lies between isn't deleted along the way: the
  screen says so and the plan can't be used.
- Marks and the plan are dropped when the drive, a byte of its table or what was found in a section is no longer the same.
- Marking changes nothing on the drive. The plan is shown first, and nothing is written before the confirmation.

## 6. Writing

- The drive is held exclusively (`O_EXCL`) from the last check to the last write to its table (#400), so nothing can mount
  or change it in between. After that its new partitions are held by their mounts.
- Straight before the first write, the drive is identified again through the open handle (serial number, size, the kernel's
  sequence number) and the table is read again. If a byte of it differs from the table the plan was made from, stop:
  nothing is written and the person sees the new state.
- Only the entries that go and Anathema's own entries change. Sector 0, the disk GUID, the usable range and all other
  entries stay byte for byte the same, in the same slots.
- Old signatures are wiped before the table is written, only inside the place and the bounds of the deleted sections, and
  every range is checked against what stays before the first is written.
- Erasing a whole drive begins with a marker in the last sector of its first MiB, which goes when the new table is there: after
  a cut the next start says that the drive was being erased, and offers only to do it again.
- Before the first of these wipes, the first sector of every section that goes gets a marker that names its entry in the
  table (id, first and last sector). It is taken away after the new table is written and read back.
- A power cut at any point leaves a drive that can be dealt with, because people who are stuck reach for `dd`:
  - before the table: the old table is there, and the same plan can be made again. The marker says which sections were being
    deleted, so the next start calls them that instead of "not recognised";
  - in the middle of writing a copy of the table: the other copy is whole. When the slots that differ can only come from
    our change, the whole copy counts, and the next change puts the other one right;
  - after it: the three partitions of an unfinished installation, which "Start over" removes. The deleted sections stay gone.
  - One state is refused: a drive that wrote the sectors of one request out of order, so that none of our entries is in the
    half that arrived. The table's other copy is whole and nothing touches the drive.
    The installer doesn't offer to mend it: nothing in such a table says whose change was cut off, and a wrong guess is
    written to what may be the only copy of somebody's files. The screen says that the files are most likely still there, and
    what to do: save them if the system on the drive still starts, and otherwise not to erase or format the drive. It is
    rare: the entries of the first 24 sections share a 4 KiB block with the table's header, and most drives write such a
    block whole or not at all.
- Afterwards the installer reads both copies of the table back, from the drive and not from memory, and compares: sector 0,
  the drive's id, the usable range and every entry not in the plan are identical, ours are what was written, and the first
  and last MiB of every section that stays hold what they held before the first write. Otherwise it stops there. The rest
  of those sections isn't read: that no write can reach them is checked before the first one.

- Afterwards the PC starts what the person chose to start, and every other system still starts. How that is done is the
  start menu's business (`chooser`, `bootmove.rs`); that it is so has to be seen in a VM, with other systems that really
  start, before a release.
- A system whose partition was deleted leaves the start menu and the boot list (`gone.rs`). Its files on an EFI system
  partition stay: that partition is never written. It counts as gone only with proof: the loader's own `grub.cfg` names a
  file system that was deleted and is nowhere else, or, where it names none, no partition of any drive is left that could
  hold such a system. Any doubt keeps it. After a power cut nobody remembers what was deleted: nothing is taken out of the
  boot list then, and a loader that finds nothing is only chosen for the menu when there is no other.

## 7. Everything else gets a reason

What isn't offered is still shown, with the reason and, where there is one, the way to make room (`installer/src/say.rs`):
Windows' Disk Management with the number of MB to type, BitLocker switched off first, GParted for Linux, `mbr2gpt` for an
old table.

## 8. Testing with a real NTFS volume

`ntfs.rs` has a test that reads a volume made by mkntfs, when `ANATHEMA_NTFS` names one. To make it (no root needed):

    truncate -s 300M v.img && mkntfs -F -Q -L "Büro" v.img && ntfs-3g v.img m
    for i in $(seq 1 600); do mkdir m/folder-with-a-long-name-$i; done; mkdir m/Windows
    head -c 1M /dev/zero > m/hiberfil.sys; fusermount -u m

With `HIBR` as the first four bytes of `hiberfil.sys` and `ANATHEMA_NTFS_ASLEEP=1` it is a sleeping Windows.
