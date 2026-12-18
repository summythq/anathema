# Portable steps 60 and 70 (Linux build host, WSL2 later, no Apple tools)

Steps 60-target and 70-stick use `hdiutil`, `diskutil`, `plutil`, `xcrun`, BSD `md5 -q` / `stat -f` and an Xcode build
of AnathemaAccel. The `-portable` variants replace them. They are additive: the Mac scripts are untouched.

| file | replaces | what changes |
|---|---|---|
| `60-target-portable.sh` | `60-target.sh` | blank target is a plain qcow2 (`qemu-img create`); no APFS made on the build host; no `udif_disk.py` |
| `guest/prep_target.sh` | (new, runs in the install guest) | finds the blank disk, `diskutil eraseDisk APFS M27 GPT`, `enableOwnership`, prints `M27_TARGET_UUID=<uuid>` |
| `70-stick-portable.sh` | `70-stick.sh` | `md5sum`/`wc -c`; FAT32 stick via `mkfs.vfat` + mtools; prebuilt AnathemaAccel; optional prebuilt loader; `--set-uuid` |
| `../../kext/AnathemaAccel/package_prebuilt.sh` | (new, Mac-side, release time) | builds the kext in a temp copy and tars it |

## Order

```
./60-target-portable.sh                 # blank qcow2 + install image (needs 50-payload and 30-root done)
./70-stick-portable.sh                  # stick with a placeholder boot-uuid (can run any time, even before 80)
./80-install.sh                         # unchanged: the guest makes the APFS volume, then installs
./70-stick-portable.sh --set-uuid       # reads the UUID from the install log, rewrites xargs.txt in stick.img
./90-boot.sh
```

`run.sh` is not changed; to use the portable pair replace `60-target 70-stick` in its step list and run `--set-uuid`
after `80-install`. The stick is not bootable until `--set-uuid` has run (the build prints `NOT BOOTABLE YET`).

`DEB=local` (60 and 70 only) runs the "QEMU host" part on the build machine itself, with `DEBDIR` a local path.
`80-install.sh` / `90-boot.sh` still use ssh to `$DEB`.

## How the UUID gets from the guest to `$WORK/target_uuid`

1. `prep_target.sh` prints `M27_TARGET_UUID=<uuid>` right after creating the volume, and `inst.sh` already ends with
   `inst: UUID <uuid>` (from `diskutil info`). `vm.sh inst` writes the guest's serial console to
   `$DEBDIR/$NAME-inst.log` on the QEMU host (`-serial file:$TAG.log`).
2. `70-stick-portable.sh --set-uuid` (no argument) reads that log (`ssh $DEB cat`, or the local file `INST_LOG=`),
   takes the last `M27_TARGET_UUID=` line and the last `inst: UUID ` line (CRs stripped), refuses a malformed value,
   and **dies if both are present and differ**. It uses the final `inst: UUID`, else the prep one.
3. It writes the uppercased UUID to `$WORK/target_uuid` (the same file and format the Mac flow produces), and rewrites
   `boot-uuid=` in `anathema/xargs.txt` inside `$WORK/stick/stick.img` in place with `mcopy`, reads it back, and also
   updates `$WORK/stick/xargs.txt`. `--set-uuid UUID` takes the value directly. A later full run of
   `70-stick-portable.sh` picks up `$WORK/target_uuid` automatically.
4. `60-target-portable.sh` deletes any old `$WORK/target_uuid` (a new blank disk gets a new UUID).

## The inst.sh hook (for the owner of `guest/inst.sh`; NOT applied)

`prep_target.sh` is not a new disk segment: `60-target-portable.sh` writes it into MiB 0 of `$NAME.inst.img`, at
512 KiB, behind `inst.sh` (assemble_inst.sh zeroes MiB 0 and puts inst.sh at the start; it is ~3 KiB). inst.sh reads
it back and pipes it to `sh -s`. Insert this ONE line in `guest/inst.sh` between line 16 (`R=$(echo "$INST" | ...)`)
and line 17 (`MP=/Volumes/M27`):

```sh
/bin/dd if="$R" bs=1024 skip=512 count=256 2>/dev/null | /usr/bin/tr -d '\000' | /bin/sh -s -- "$INST" || { say "prep_target FAILED"; say "DONE FAIL"; exit 1; }
```

On an image without prep_target.sh (the Mac flow) that region is zero, `tr` leaves nothing, `sh -s` runs an empty
script and exits 0, so the line is a no-op there and the Mac flow keeps working. Also update the comment in inst.sh
that says the target is made on the Mac. The existing "wait for `diskutil mount M27`" loop then finds the volume
prep_target.sh made. If a volume named M27 already exists (Mac-made target), prep_target.sh leaves it alone.

## prep_target.sh safety rules

It writes to one disk only, and only when ALL hold: not the INST disk; whole-disk size is exactly 36507222016 bytes
(`$2`, same constant as `SIZE` in 60-target-portable.sh); `diskutil list` shows no partitions; the first and the last
MiB read as all zero (`dd` + `tr -d '\000' | wc -c`). Exactly one such disk must exist, otherwise it prints
`inst: prep: FAIL ...` and nothing is touched. The erase is `eraseDisk APFS M27 GPT`, then (if the volume is not
there) `partitionDisk ... GPT APFS M27 R`, 3 attempts with pauses.

## AnathemaAccel and Apple code

`70-stick-portable.sh` takes `ACCEL_KEXT=` (a `.kext` dir or the `.tar.gz`), else `$WORK/prebuilt/AnathemaAccel.kext`
or `.kext.tar.gz`; it checks Info.plist, the Mach-O magic and the bundle id. A Mac with Xcode and no prebuilt kext
still builds it (old behaviour). Release: `kext/AnathemaAccel/package_prebuilt.sh OUT.tar.gz` (output on this Mac:
the kext binary is byte-identical to the one the Mac pipeline built, md5 30fb8cfb5a98925e00083a5ff21ef562).

Does the kext contain Apple binaries? The sources are ours (`AnathemaAccel.cpp`, `AnathemaGA.cpp`, `info.c`, headers
`AGDC.h`, `RuntimeVT.h`) and Info.plist is ours, but the link is not Apple-free: `build.sh` compiles against the SDK's
Kernel.framework headers and links `-lkmodc++ -lkmod -lcc_kext` from `$SDK/usr/lib`. In the SDK used here
`libkmod.a` (4 KB) and `libkmodc++.a` (2 KB) exist (`libcc_kext.a` does not), so the kext carries a few KB of Apple
object code (kmod_info start/stop stubs, `_OSKextGetCurrent*`, static ctor/dtor helpers) plus header-inlined code.
Everything else is an undefined symbol resolved against the kernel at load time (`nm`: only `_IOLog` shown external,
no embedded Apple kexts or kernel). So "own code plus a few KB of SDK kext-link stubs". Whether that is OK to ship
in a release tarball is a licensing call, not a technical one; if not, the stubs (`kmod_info`, `_start`/`_stop`) can
be replaced by our own few lines.

## Still Mac-only

- Steps 00-50: now portable too (`05-src-portable.sh` extracts the 27.3 system from Apple's installer, then
  `20`/`30`/`50-*-portable.sh`); the whole Linux flow is in `docs/m27-linux.md`.
- (no longer) Building our kexts from source: `M27_KEXT_LINUX=1 70-stick-portable.sh` builds them on Linux with LLVM
  clang and `anathema-kextld` once `kext/fetch_kernel_headers.py` has fetched the SDK's Kernel.framework headers. It is
  opt-in: Mac-built kexts stay the default until the Linux builds are shown equivalent (`tools/m27/kext/README.md`).
- The install helper images (`stick_inst.img`, `ws_inst.img`) are Apple bits already on the QEMU host (see Gaps).
- KDK input: still just `$KDK_DIR` paths; where they come from is undecided.
- The loader: builds on Linux with cargo and the `x86_64-unknown-uefi` target (needs rustup, or a prebuilt EFI via
  `LOADER_EFI=`). The Debian box used for testing has cargo from apt but no uefi target, so it used a prebuilt EFI.

## Known difference: xkc.bin is not byte-identical to the Mac's

`tools/kcbuild.py` walks the kext directories with `os.walk` and keeps the OS's directory order, so on ext4 the
prelink-info plist inside xkc.bin lists the pseudo-extension entries (System.kext/PlugIns/IONVRAMFamily and friends) in
a different order than on APFS. Same size, one 5.6 KB region differs (offset 0xa241b9..0xa258b1), identical entries
shuffled. Every other file in the stick is byte-identical. The result is stable across Linux runs. Making it
reproducible everywhere needs `dn.sort()` / sorted bundle discovery in `kcbuild.py` (not changed here); that gives a
third byte layout, so it will not match the Mac's old file either. Needs a VM boot test.

## To test in the VM later

1. `vm.sh inst` with the new qcow2 and the hooked inst.sh: does `diskutil eraseDisk` work in the helper (earlier notes
   say erasing in the guest failed with "device busy")? The three-attempt loop shows diskutil's output in the log.
2. Does the helper's `tr`, `dd` on `/dev/rdiskN` with `bs=1024 skip=512` and `/bin/sh -s` work as in the dry run (they
   did on this Mac's macOS 27.3)?
3. Is the target disk named differently or sized differently in the guest (the size match is on exactly 36507222016).
4. That `M27_TARGET_UUID=` and `inst: UUID` appear in `$NAME-inst.log` and agree, and `--set-uuid` finds them.
5. Does diag.sh still run MiB 0 correctly with prep_target.sh sitting behind inst.sh at 512 KiB (inst.sh `exit 0`s
   before anything after it could be parsed, but diag.sh's reader is unseen).
6. Boot the stick built on Linux (the reordered xkc.bin plist) against the installed target.

## root-apply: step 80 on the host (no VM)

`anathema-media root-apply` (crate `crates/anathema-rootapply`) does on an extracted root tree what
`guest/apply.sh` and the user part of `guest/inst.sh` do inside the helper VM: dslocal users and groups (the login
user, admin membership, ShadowHashData from the payload creds), launchd `disabled.plist` and `disabled.501.plist`,
the defaults/PlistBuddy edits, the aot list (`list.tsv`), the patched binaries with their modes and owners, and the
wallpaper index. It runs as an ordinary user on Linux, macOS or Windows and handles binary and XML plists.

    anathema-media root-apply <TREE> <PAYLOAD> --manifest apply.jsonl \
        [--base-manifest base.jsonl] [--dslocal-src DIR] [--move-cache]

- `TREE`: the main, overlay and signed root tars extracted in that order. `PAYLOAD`: the extracted payload tar.
- `--base-manifest`: owners and modes from the root tars' headers (`portable/rootapply-verify/tar_manifest.py`). Without
  it, files root-apply did not touch are assumed root:wheel.
- `--dslocal-src`: a dslocal `Default` directory to copy users/groups from first (what inst.sh copies from the helper).
  An unreadable directory, or one with no records, is an error.
- Entries the host user cannot enter or read (the 27.3 tar has dslocal `Default` at 0600, `usr/sbin/visudo` at 0111)
  are opened up on the host first. Their real modes go to the manifest, so the APFS writer restores them.

### Ownership manifest

The host cannot chown to root, so owners and modes go to a JSON-lines file that the APFS image writer applies:

- One object per line: `{"path":"/System/Library/LaunchDaemons/x.plist","uid":0,"gid":0,"mode":420,"flags":0}`.
- `path` is absolute inside the volume ("/" is the volume root), with no trailing slash, and is the real path
  (`/private/var/db/...`, never `/var/db/...`).
- `mode` holds the permission bits only (`st_mode & 0o7777`, including setuid, setgid and sticky), in decimal. The file
  type comes from the tree. `flags` holds BSD `st_flags` and is 0 in practice.
- Later lines win for the same path, so `cat base.jsonl apply.jsonl` is the full picture. Readers ignore unknown keys
  and lines for paths that are not in the tree (root-apply moves files, e.g. `x.plist` to `x.plist.off`).
- A path in no manifest is uid 0, gid 0, with its mode from the tree.
- root-apply writes one line for every path it created, wrote, moved (whole moved subtree), chmodded, chowned or had
  to open up.

### Verification against the real apply.sh

`portable/rootapply-verify/verify_all.sh` (run on the Linux box, one VM at a time) does this:

1. It freezes copies of the payload and root tars once they have stopped changing.
2. It runs the real `inst.sh` and `apply.sh` in the helper VM on a blank target. A `vd()` hook (`dump.sh`) writes a
   stat listing of the target, a tar of every path apply.sh touches, and the helper's dslocal to a marked raw disk.
3. It extracts the same tars on the host and runs root-apply with `--dslocal-src` set to the helper's dslocal.
4. It compares the two results. `compare_tar.py` covers type, owner, mode, link target and plist values, with random
   UUIDs and the record's creationTime normalized. `compare.py` covers the full stat listing.

`HOST_ONLY=1` skips the VM and reuses the last guest dump. The blank target is a 36507222016-byte disk with an
empty APFS volume "M27", made once with hdiutil as in 60-target.sh. Each run uses a fresh qcow2 overlay on top of it.

Result on 2026-12-11 (no-tahoe payload, 1278 touched paths, 208618 paths in all):

- Every plist, dslocal record, owner and mode is equal.
- What remains is expected:
  - Key order inside some binary plists differs, because PlistBuddy and defaults reorder keys. Sizes then differ by a
    few bytes. launchd and opendirectoryd read these files as dictionaries, so the order does not matter.
  - `/.TemporaryItems`, which the guest creates when it mounts the volume.
- Not checked yet: file contents by hash. The helper has no `shasum`, so `dump.sh` now uses `/sbin/md5 -r`, which has
  not had a guest run yet.

### Finding: erasing the target in the helper fails

`diskutil eraseDisk` inside the helper fails on every attempt with `Error: -69877: Couldn't open device` (this answers
item 1 of "To test in the VM later"). The helper can install onto a target that already has a blank APFS volume
"M27". Host-side APFS writing replaces this step entirely.

### Not ported: `usb/fix-usb/pay/apply.sh`

This file carries the same disable lists as `guest/apply.sh`, plus some stick-only additions:

- the M27Installer bits
- `com.apple.DiskArbitrationAgent` in `disabled.501.plist`

Its `disabled.plist` also lacks `modelmanagerd`. root-apply follows `guest/apply.sh` (the installed system). A stick
build would need those additions behind a flag.
