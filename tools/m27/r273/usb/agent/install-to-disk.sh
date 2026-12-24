#!/bin/sh
# install-to-disk.sh: erase an internal disk and copy the running m27 stick root onto it.
# Runs as root from the M27 Installer app (see usb/app) on the booted stick.
#   usage: install-to-disk.sh [--dry-run] diskN|diskNsM
#   diskN:   whole-disk mode, erases the entire disk (GPT + new ESP + APFS).
#   diskNsM: partition mode, erases only that partition and uses the EFI partition right before it as the ESP;
#            that ESP is overwritten, so it is read first and refused if it holds other boot loaders;
#            the rest of the disk (including the stick and its ESP) is left alone.
# Every step logs "m27inst: ..." to stdout and appends to $M27_LOG (default /var/log/m27-install.log).
# --dry-run: validation (read-only diskutil queries) still runs; everything that would change a disk
# is only printed as "m27inst: + <command>". Ends with "m27inst: DONE" or "m27inst: FAIL <reason>".
# SAFETY GATE runs first, before argument parsing, even for --dry-run; no flag or env var overrides it.

# ---- SAFETY GATE: real x86_64 (not Apple Silicon, not Rosetta), macOS 27.3 build 26C62, installer-mode marker, root volume M27
gate_fail() { echo "m27inst: FAIL safety gate: $1 (this only runs from the anathema 27.3 usb stick)"; exit 3; }
# ask the CPU itself: anathema's userland may call itself arm64. A real Apple chip has no x86 vendor string.
case $(/usr/sbin/sysctl -n machdep.cpu.vendor 2>/dev/null) in
  GenuineIntel|AuthenticAMD) ;;
  "") case $(/usr/sbin/sysctl -n machdep.cpu.brand_string 2>/dev/null) in *Intel*|*AMD*) ;; *) gate_fail "not an Intel or AMD processor" ;; esac ;;
  *) gate_fail "not an Intel or AMD processor" ;;
esac
[ "$(/usr/sbin/sysctl -n sysctl.proc_translated 2>/dev/null || echo 0)" = 0 ] || gate_fail "Rosetta"
[ "$(/usr/bin/sw_vers -buildVersion 2>/dev/null)" = 26C62 ] || gate_fail "not build 26C62"
case $(/usr/bin/sw_vers -productVersion 2>/dev/null) in 27.3|27.3.*) ;; *) gate_fail "not macOS 27.3" ;; esac
[ -e /usr/local/m27/installer-mode ] || gate_fail "no installer-mode marker"
[ "$(/usr/sbin/diskutil info -plist / 2>/dev/null | /usr/bin/plutil -extract VolumeName raw -o - - 2>/dev/null)" = M27 ] || gate_fail "root volume is not named M27"

DRY=0
TARGET=
for a in "$@"; do
  case $a in
    --dry-run) DRY=1 ;;
    disk[0-9]*) TARGET=$a ;;
    *) echo "m27inst: FAIL bad argument: $a"; exit 2 ;;
  esac
done
[ -n "$TARGET" ] || { echo "usage: $0 [--dry-run] diskN|diskNsM"; exit 2; }


if [ -z "${M27_LOG:-}" ]; then
  if [ "$DRY" = 1 ]; then M27_LOG=${TMPDIR:-/private/tmp}/m27-install-dryrun.log; else M27_LOG=/var/log/m27-install.log; fi
fi
LOG=$M27_LOG

# Re-exec once so that stdout+stderr of every child also lands in the log (and the app's pipe).
if [ -z "${M27_INNER:-}" ]; then
  RCF=$(/usr/bin/mktemp /private/tmp/m27rc.XXXXXX) || exit 1
  { M27_INNER=1 M27_LOG=$LOG /bin/sh "$0" "$@" 2>&1; echo $? >"$RCF"; } | /usr/bin/tee -a "$LOG"
  rc=$(/bin/cat "$RCF"); /bin/rm -f "$RCF"
  exit "${rc:-1}"
fi

MIN_BYTES=64000000000

SRC_MP=/private/tmp/m27src
DST_MP=/private/tmp/m27dst
CLEANUP_MOUNTS=0

log() { echo "m27inst: $*"; }
cleanup() {
  if [ "$CLEANUP_MOUNTS" = 1 ] && [ "$DRY" = 0 ]; then
    /usr/sbin/diskutil unmount force "$SRC_MP" >/dev/null 2>&1
    /usr/sbin/diskutil unmount force "$DST_MP" >/dev/null 2>&1
  fi
}
fail() { echo "m27inst: FAIL $*"; cleanup; exit 1; }
# run: print the command; execute it unless --dry-run; any failure is fatal
run() {
  echo "m27inst: + $*"
  [ "$DRY" = 1 ] && return 0
  "$@" || fail "command failed: $*"
}
# pget <plist key path> <diskutil info arg>: prints the value, empty when absent
pget() { /usr/sbin/diskutil info -plist "$2" 2>/dev/null | /usr/bin/plutil -extract "$1" raw -o - - 2>/dev/null; }
# lget <plist key path> <diskutil list arg>
lget() { /usr/sbin/diskutil list -plist "$2" 2>/dev/null | /usr/bin/plutil -extract "$1" raw -o - - 2>/dev/null; }

# esp_foreign <raw ESP image>: prints the folders of other boot loaders found in it, nothing when there are none.
# It matches FAT directory entries (the 8.3 name padded to 11 bytes, then an attribute byte with the directory bit), so
# the same words inside a file don't count; long names show up as their short form (Microsoft is MICROS~1).
# Returns non-zero when the image could not be checked.
esp_foreign() {
  [ -r "$1" ] && [ -s "$1" ] || return 2
  _pat=
  for _n in 'MICROS~1' MICROSOF UBUNTU DEBIAN FEDORA CENTOS REDHAT ROCKY 'ALMALI~1' ARCH OPENSUSE MANJARO 'ENDEAV~1' \
            GARUDA GENTOO NIXOS KALI ZORIN LINUX 'LINUXM~1' 'POP_OS~1' SYSTEMD GRUB REFIND LIMINE OC CLOVER APPLE; do
    _pat="$_pat|$(printf '%-11s' "$_n")"
  done
  # NULs become newlines so that grep never has to hold a long run of empty space as one line, and a run of them only
  # one (-s): a mostly empty partition is hundreds of millions of empty lines otherwise, which takes grep minutes
  _hits=$(LC_ALL=C /usr/bin/tr -s '\000' '\n' <"$1" |
    LC_ALL=C /usr/bin/grep -a -o -E "(${_pat#|})[$(printf '\020\021\022\023\024\025\026\027')]")
  case $? in 0|1) ;; *) return 2 ;; esac
  printf '%s' "$_hits" | LC_ALL=C /usr/bin/cut -c1-11 | LC_ALL=C /usr/bin/sort -u | /usr/bin/tr -d ' ' | /usr/bin/tr '\n' ' '
  # EFI/BOOT/BOOTX64.EFI is all that many systems install. It is ours only if our loader is on the volume (the
  # marker is a string it prints). Attribute after the name: any file bit set, or none (a NUL, so end of line here).
  _file="BOOTX64 EFI([$(printf '\001\002\003\004\005\006\007\040\041\042\043\044\045\046\047')]|$)"
  LC_ALL=C /usr/bin/tr -s '\000' '\n' <"$1" | LC_ALL=C /usr/bin/grep -a -q -E "$_file"
  case $? in
    0) LC_ALL=C /usr/bin/grep -a -q -F 'anathema-xboot: ' "$1"
       case $? in 0) ;; 1) printf 'EFI/BOOT/BOOTX64.EFI ' ;; *) return 2 ;; esac ;;
    1) ;;
    *) return 2 ;;
  esac
}

# whole physical disk(s) backing the running root: APFS physical stores of / (the stick), else ParentWholeDisk
root_disks() {
  _n=0; _found=0
  while [ "$_n" -lt 8 ]; do
    _s=$(pget "APFSPhysicalStores.$_n.APFSPhysicalStore" /)
    [ -n "$_s" ] || break
    pget ParentWholeDisk "$_s"; _found=1; _n=$((_n + 1))
  done
  [ "$_found" = 1 ] || pget ParentWholeDisk /
}

# APFS physical store partition(s) (diskNsM) of the container that holds /
root_stores() {
  _n=0
  while [ "$_n" -lt 8 ]; do
    _s=$(pget "APFSPhysicalStores.$_n.APFSPhysicalStore" /)
    [ -n "$_s" ] || break
    echo "$_s"; _n=$((_n + 1))
  done
}

# apfs_on_target: sets OLDC to the APFS containers that lie on $TARGET, empty when there are none. Erasing the target
# takes such a container with it, whole: one that also lies on another partition or drive (a Mac's Fusion drive) would
# lose that part too. Non-zero with the reason in APFS_WHY for those, and when the list can't be read for certain.
apfs_on_target() {
  OLDC=; APFS_WHY="cannot read the list of APFS containers"
  _apl=$(/usr/sbin/diskutil apfs list -plist 2>/dev/null) || return 1
  _nc=$(aget Containers); case $_nc in ''|*[!0-9]*) return 1 ;; esac
  _i=0
  while [ "$_i" -lt "$_nc" ]; do
    _c=$(aget "Containers.$_i.ContainerReference")
    _ns=$(aget "Containers.$_i.PhysicalStores"); case $_ns in ''|*[!0-9]*) return 1 ;; esac
    _here=0; _else=; _j=0
    while [ "$_j" -lt "$_ns" ]; do
      _s=$(aget "Containers.$_i.PhysicalStores.$_j.DeviceIdentifier"); [ -n "$_s" ] || return 1
      case $MODE:$_s in
        "partition:$TARGET"|"disk:$TARGET"|"disk:${TARGET}s"*) _here=1 ;;
        *) _else="$_else $_s" ;;
      esac
      _j=$((_j + 1))
    done
    if [ "$_here" = 1 ]; then
      [ -n "$_c" ] || return 1
      [ -z "$_else" ] || { APFS_WHY="the APFS container $_c on $TARGET also lies on$_else, which would be erased with it"; return 1; }
      [ "$MODE" = disk ] || [ -z "$OLDC" ] || { APFS_WHY="more than one APFS container claims $TARGET"; return 1; }
      OLDC="${OLDC:+$OLDC }$_c"
    fi
    _i=$((_i + 1))
  done
}
# aget <key path>: from the list apfs_on_target just read. For an array plutil prints the number of entries.
aget() { printf '%s\n' "$_apl" | /usr/bin/plutil -extract "$1" raw -o - - 2>/dev/null; }

# drop_data_line <fstab of the copy>: older versions listed the stick's own Data stand-in volume there. On the
# installed system macOS would mount the stick's volume, read-write, whenever the stick is plugged in.
drop_data_line() {
  [ -f "$1" ] || return 0
  /usr/bin/awk '$2 != "/System/Volumes/Data"' "$1" >"$1.new" && /bin/cat "$1.new" >"$1" && /bin/rm -f "$1.new"
}

# ---------------------------------------------------------------- a. validate
case $TARGET in
  disk[0-9]|disk[0-9][0-9]|disk[0-9][0-9][0-9]) MODE=disk ;;
  disk[0-9]s[0-9]|disk[0-9]s[0-9][0-9]|disk[0-9][0-9]s[0-9]|disk[0-9][0-9]s[0-9][0-9]|disk[0-9][0-9][0-9]s[0-9]|disk[0-9][0-9][0-9]s[0-9][0-9]) MODE=partition ;;
  *) echo "m27inst: target $TARGET dry-run=$DRY log=$LOG"; fail "not a disk or partition identifier (diskN or diskNsM): $TARGET" ;;
esac
log "target $TARGET mode=$MODE dry-run=$DRY log=$LOG"
[ "$DRY" = 1 ] || [ "$(/usr/bin/id -u)" = 0 ] || fail "must run as root"
ROOTS=$(root_disks)
[ -n "$ROOTS" ] || fail "cannot determine the disk backing /"
if [ "$MODE" = disk ]; then
  [ "$(pget WholeDisk "$TARGET")" = true ] || fail "$TARGET is not a whole disk"
  case $(pget VirtualOrPhysical "$TARGET") in Virtual) fail "$TARGET is a virtual (synthesized) disk" ;; esac
  [ -n "$(pget APFSPhysicalStores.0.APFSPhysicalStore "$TARGET")" ] && fail "$TARGET is an APFS container, not a physical disk"
  for r in $ROOTS; do [ "$r" != "$TARGET" ] || fail "$TARGET holds the running system (backs /); refusing"; done
  SIZE=$(pget TotalSize "$TARGET")
  [ -n "$SIZE" ] || fail "cannot read size of $TARGET"
  [ "$SIZE" -ge "$MIN_BYTES" ] || fail "$TARGET is $SIZE bytes, need at least $MIN_BYTES"
  MODEL=$(pget MediaName "$TARGET")
  log "target ok: $TARGET '$MODEL' $SIZE bytes; running root is on: $ROOTS"
fi

# stick ESP: the EFI partition on the disk backing /
STICK=$(echo "$ROOTS" | /usr/bin/head -n1)
STICK_ESP=
i=0
while [ "$i" -lt 12 ]; do
  c=$(lget "AllDisksAndPartitions.0.Partitions.$i.Content" "$STICK")
  [ -n "$c" ] || break
  if [ "$c" = EFI ]; then STICK_ESP=$(lget "AllDisksAndPartitions.0.Partitions.$i.DeviceIdentifier" "$STICK"); break; fi
  i=$((i + 1))
done
if [ -z "$STICK_ESP" ]; then
  [ "$DRY" = 1 ] || fail "no EFI partition found on the stick disk $STICK"
  log "dry-run: no EFI partition on $STICK (a real stick has one), using a placeholder"; STICK_ESP=${STICK}s1
fi
log "stick ESP: $STICK_ESP"

ESP_PART=
if [ "$MODE" = partition ]; then
  [ "$(pget WholeDisk "$TARGET")" = false ] || fail "$TARGET is not a partition"
  case $(pget VirtualOrPhysical "$TARGET") in Virtual) fail "$TARGET is a virtual (synthesized) volume" ;; esac
  for r in $(root_stores); do [ "$r" != "$TARGET" ] || fail "$TARGET is an APFS physical store backing / (the running system); refusing"; done
  [ "$TARGET" != "$STICK_ESP" ] || fail "$TARGET is the stick ESP; refusing"
  TCONTENT=$(pget Content "$TARGET")
  [ "$TCONTENT" != EFI ] || fail "$TARGET is an EFI partition, not a data partition"
  SIZE=$(pget TotalSize "$TARGET")
  [ -n "$SIZE" ] || fail "cannot read size of $TARGET"
  [ "$SIZE" -ge "$MIN_BYTES" ] || fail "$TARGET is $SIZE bytes, need at least $MIN_BYTES"
  PARENT=$(pget ParentWholeDisk "$TARGET")
  [ -n "$PARENT" ] || fail "cannot determine the parent disk of $TARGET"
  # ESP = the partition immediately before the target on the same disk
  PREV=; i=0; FOUND=0
  while [ "$i" -lt 32 ]; do
    d=$(lget "AllDisksAndPartitions.0.Partitions.$i.DeviceIdentifier" "$PARENT")
    [ -n "$d" ] || break
    if [ "$d" = "$TARGET" ]; then FOUND=1; break; fi
    PREV=$d; i=$((i + 1))
  done
  [ "$FOUND" = 1 ] || fail "$TARGET not found in the partition table of $PARENT"
  [ -n "$PREV" ] || fail "$TARGET is the first partition of $PARENT, so it has no ESP before it"
  [ "$(pget Content "$PREV")" = EFI ] || fail "partition before $TARGET is $PREV ($(pget Content "$PREV")), not an EFI partition"
  [ "$PREV" != "$STICK_ESP" ] || fail "partition before $TARGET is the stick ESP $STICK_ESP; refusing"
  PREV_SZ=$(pget TotalSize "$PREV"); STICK_SZ=$(pget TotalSize "$STICK_ESP")
  if [ -n "$STICK_SZ" ]; then
    [ -n "$PREV_SZ" ] && [ "$PREV_SZ" -ge "$STICK_SZ" ] || fail "ESP $PREV ($PREV_SZ bytes) is smaller than the stick ESP ($STICK_SZ bytes)"
  elif [ "$DRY" = 0 ]; then fail "cannot read the stick ESP size"; fi
  ESP_PART=$PREV
  # that ESP gets overwritten with ours: before anything destructive, read it raw (never mounted) and refuse if another
  # system starts from it, or if it cannot be read
  if [ "$DRY" = 1 ]; then
    echo "m27inst: + dd if=/dev/r$ESP_PART of=<tmp image> bs=1m, then refuse if it holds other boot loaders"
  else
    [ -n "$PREV_SZ" ] || fail "cannot read the size of the startup partition $ESP_PART; nothing was erased"
    log "checking the startup partition $ESP_PART for other boot loaders ($((PREV_SZ / 1048576)) MiB); this can take a while"
    IMG=$(/usr/bin/mktemp /private/var/tmp/m27esp.XXXXXX) || fail "mktemp"
    /usr/sbin/diskutil unmount force "/dev/$ESP_PART" >/dev/null 2>&1
    /bin/dd if="/dev/r$ESP_PART" of="$IMG" bs=1m 2>/dev/null && [ "$(/usr/bin/stat -f %z "$IMG")" = "$PREV_SZ" ] \
      || { /bin/rm -f "$IMG"; fail "cannot read the startup partition $ESP_PART, so it is not safe to overwrite; nothing was erased"; }
    OTHER=$(esp_foreign "$IMG") || { /bin/rm -f "$IMG"; fail "cannot check the startup partition $ESP_PART; nothing was erased"; }
    /bin/rm -f "$IMG"
    [ -z "$OTHER" ] \
      || fail "the startup partition $ESP_PART holds other boot loaders (${OTHER% }) and installing here would overwrite it; nothing was erased"
    log "startup partition $ESP_PART holds no other boot loader"
  fi
  MODEL=$(pget MediaName "$TARGET")
  log "mode: PARTITION. erasing only $TARGET ($SIZE bytes) on $PARENT; ESP $ESP_PART is overwritten too; the rest of $PARENT is kept"
  log "target ok: $TARGET; running root is on: $ROOTS"
else
  log "mode: WHOLE DISK. erasing all of $TARGET"
fi

apfs_on_target || fail "$APFS_WHY; nothing was erased"
FOUNDC=$OLDC
# right before the erase once more: a drive can have been plugged in or pulled out since
same_apfs() {
  [ "$DRY" = 1 ] && return 0
  apfs_on_target || fail "$APFS_WHY; nothing was erased"
  [ "$OLDC" = "$FOUNDC" ] || fail "the APFS containers on $TARGET changed ('$FOUNDC', now '$OLDC'); nothing was erased"
}

# ---------------------------------------------------------------- b. erase + APFS
START=$(/bin/date +%s)
log "erasing now"   # the app reads this: a failure before this line changed nothing
if [ "$MODE" = partition ]; then
  echo "m27inst: + diskutil unmount force /dev/$TARGET (errors ignored)"
  [ "$DRY" = 1 ] || /usr/sbin/diskutil unmount force "/dev/$TARGET" >/dev/null 2>&1
  # a partition that already holds an APFS container (an earlier install) can't be erased directly: delete that
  # container first (it is never the running root's: the root store check above refused that case)
  if [ -n "$OLDC" ]; then
    log "$TARGET holds APFS container $OLDC from an earlier install; deleting it"
    run /usr/sbin/diskutil unmountDisk force "/dev/$OLDC"
    same_apfs
    # with a name the partition is reformatted (JHFS+) and kept; without one diskutil removes it from the partition map
    run /usr/sbin/diskutil apfs deleteContainer "$OLDC" M27TMP
  else
    same_apfs
  fi
  # an Apple_APFS-typed partition with no attached container is claimed by the APFS driver at boot, and both
  # eraseVolume and createContainer refuse it. Prepare target partitions with a plain data type (e.g. 0700).
  if [ -z "$OLDC" ] && [ "$(pget Content "$TARGET")" = Apple_APFS ]; then
    fail "$TARGET is typed Apple_APFS but holds no container macOS can use; give it a plain data type (gdisk/sgdisk type 0700) and retry"
  fi
  run /usr/sbin/diskutil eraseVolume APFS M27 "/dev/$TARGET"
else
  run /usr/sbin/diskutil unmountDisk force "/dev/$TARGET"
  same_apfs
  run /usr/sbin/diskutil eraseDisk APFS M27 GPT "/dev/$TARGET"
fi

if [ "$DRY" = 1 ]; then
  NEW_DEV=diskXs1; NEW_UUID=00000000-0000-0000-0000-000000000000; DST=/Volumes/M27-NEW
  if [ "$MODE" = partition ]; then TGT_ESP=$ESP_PART; else TGT_ESP=${TARGET}s1; fi
else
  # Resolve by device id, never by name: the running stick volume is also called M27.
  if [ "$MODE" = partition ]; then
    TGT_ESP=$ESP_PART; APFS_PART=$TARGET
  else
    TGT_ESP=; APFS_PART=; i=0
    while [ "$i" -lt 12 ]; do
      c=$(lget "AllDisksAndPartitions.0.Partitions.$i.Content" "$TARGET")
      [ -n "$c" ] || break
      d=$(lget "AllDisksAndPartitions.0.Partitions.$i.DeviceIdentifier" "$TARGET")
      [ "$c" = EFI ] && TGT_ESP=$d
      [ "$c" = Apple_APFS ] && APFS_PART=$d
      i=$((i + 1))
    done
    [ -n "$TGT_ESP" ] || fail "no EFI partition on $TARGET after erase"
    [ -n "$APFS_PART" ] || fail "no APFS partition on $TARGET after erase"
  fi
  CONT=$(pget APFSContainerReference "$APFS_PART")
  [ -n "$CONT" ] || fail "no APFS container for $APFS_PART"
  NEW_DEV=; i=0
  while [ "$i" -lt 8 ]; do
    n=$(lget "AllDisksAndPartitions.0.APFSVolumes.$i.VolumeName" "$CONT")
    [ -n "$n" ] || break
    if [ "$n" = M27 ]; then NEW_DEV=$(lget "AllDisksAndPartitions.0.APFSVolumes.$i.DeviceIdentifier" "$CONT"); break; fi
    i=$((i + 1))
  done
  [ -n "$NEW_DEV" ] || fail "new M27 volume not found in container $CONT"
  DST=$(pget MountPoint "/dev/$NEW_DEV")
  if [ -z "$DST" ]; then
    run /usr/sbin/diskutil mount "/dev/$NEW_DEV"
    DST=$(pget MountPoint "/dev/$NEW_DEV")
  fi
  [ -n "$DST" ] && [ -d "$DST" ] || fail "new volume $NEW_DEV has no mount point"
  case $(pget ParentWholeDisk "$NEW_DEV") in "$CONT") ;; *) fail "volume $NEW_DEV is not in container $CONT" ;; esac
  NEW_UUID=$(pget VolumeUUID "/dev/$NEW_DEV")
  [ -n "$NEW_UUID" ] || fail "no VolumeUUID for $NEW_DEV"
  # the stick container has a VM-role volume for /System/Volumes/VM; give the target one too
  /usr/sbin/diskutil apfs addVolume "$CONT" APFS VM -role V -nomount >/dev/null 2>&1 \
    && log "added VM volume to $CONT" || log "WARNING: could not add a VM volume (mount-phase-1 creates one at first boot)"
fi
log "new volume: $NEW_DEV at $DST uuid $NEW_UUID, ESP $TGT_ESP, container store on ${APFS_PART:-$TARGET}"
run /usr/sbin/diskutil enableOwnership "$DST"

# ---------------------------------------------------------------- c. copy the live root
log "copy size: $(/bin/df -k / | /usr/bin/awk 'NR==2{printf "%d", $3/1024}') MiB (approximate, for the progress bar)"
log "copying / to $DST (tar, this takes a while)"
if [ "$DRY" = 1 ]; then
  echo "m27inst: + cd / && /usr/bin/tar --one-file-system -cpf - --xattrs --acls --fflags --mac-metadata --numeric-owner --exclude ./private/var/vm ... . | (cd $DST && /usr/bin/tar -xpf - --xattrs --acls --fflags --mac-metadata --numeric-owner)"
else
  T=$(/usr/bin/mktemp -d /private/var/tmp/m27cp.XXXXXX) || fail "mktemp"
  /usr/bin/mkfifo "$T/cnt" || fail "mkfifo"
  /usr/bin/wc -c <"$T/cnt" >"$T/bytes" &
  WCPID=$!
  ( while :; do /bin/sleep 30; echo "m27inst: ... copying, $(/bin/df -k "$DST" | /usr/bin/awk 'NR==2{printf "%d MiB used on target", $3/1024}')"; done ) &
  HBPID=$!
  CP0=$(/bin/date +%s)
  {
    cd / && /usr/bin/tar --one-file-system -cpf - --xattrs --acls --fflags --mac-metadata --numeric-owner \
      --exclude ./private/var/vm --exclude ./private/var/run --exclude ./private/tmp \
      --exclude ./private/var/folders --exclude ./Volumes --exclude ./dev \
      --exclude ./.fseventsd --exclude ./.Spotlight-V100 \
      --exclude ./usr/local/bin/anathema-bootlog --exclude ./Library/LaunchDaemons/com.anathema.bootlog.plist \
      --exclude ./private/var/log/m27-install.log .
    echo $? >"$T/rc1"
  } | /usr/bin/tee "$T/cnt" | {
    cd "$DST" && /usr/bin/tar -xpf - --xattrs --acls --fflags --mac-metadata --numeric-owner
    echo $? >"$T/rc2"
  }
  wait "$WCPID" 2>/dev/null
  kill "$HBPID" 2>/dev/null; wait "$HBPID" 2>/dev/null
  RC1=$(/bin/cat "$T/rc1" 2>/dev/null); RC2=$(/bin/cat "$T/rc2" 2>/dev/null)
  BYTES=$(/bin/cat "$T/bytes" 2>/dev/null | /usr/bin/tr -d ' ')
  /bin/rm -rf "$T"
  [ "$RC2" = 0 ] || fail "tar extract failed (exit ${RC2:-?})"
  # a live system can have files vanish or be unreadable while it is archived: warn, the extract side is what must succeed
  [ "$RC1" = 0 ] || log "WARNING: tar create exited ${RC1:-?} (some source files were skipped, see above)"
  log "copied ${BYTES:-?} bytes of archive in $(( $(/bin/date +%s) - CP0 )) s"
fi
# tar --one-file-system skips mount points: /System/Volumes/{VM,...} would be missing on the copy, and at first boot
# mount-phase-1 cannot create them on the still read-only root (panic: boot task failure: mount-phase-1)
for d in /System/Volumes/*; do [ -d "$d" ] && run /bin/mkdir -p "$DST$d"; done
[ "$DRY" = 1 ] || [ -d "$DST/System/Volumes/VM" ] || run /bin/mkdir -p "$DST/System/Volumes/VM"
# recreate the excluded directories (empty, right modes)
run /bin/mkdir -p "$DST/private/var/vm" "$DST/private/var/run" "$DST/private/tmp" "$DST/private/var/folders" "$DST/Volumes" "$DST/dev"
run /bin/chmod 755 "$DST/private/var/vm"
run /bin/chmod 775 "$DST/private/var/run"
run /usr/sbin/chown root:daemon "$DST/private/var/run"
run /bin/chmod 1777 "$DST/private/tmp"
run /bin/chmod 755 "$DST/private/var/folders"
run /bin/chmod 755 "$DST/Volumes"
run /bin/chmod 555 "$DST/dev"
run /usr/sbin/chown root:wheel "$DST/private/var/vm" "$DST/private/tmp" "$DST/private/var/folders" "$DST/Volumes" "$DST/dev"
if [ "$DRY" = 1 ]; then
  echo "m27inst: + leave lines for /System/Volumes/Data out of $DST/private/etc/fstab"
else
  drop_data_line "$DST/private/etc/fstab" || fail "cannot take the stick's Data volume out of fstab on the copy"
fi
# The app icons this system drew before the login and during the copy (crates/anathema-icons): what tar missed goes over
# now, so that the first login on the new disk shows them at once. Without them they are drawn there: no reason to fail.
ICONS=/Library/Anathema/anathema-update-helper
if [ -x "$ICONS" ]; then
  if [ "$DRY" = 1 ]; then echo "m27inst: + $ICONS icons hand-over $DST"; else "$ICONS" icons hand-over "$DST" || log "WARNING: no icons for the new disk"; fi
fi
# the installed system must not start the installer
run /bin/rm -f "$DST/usr/local/m27/installer-mode"
[ "$DRY" = 1 ] || [ ! -e "$DST/usr/local/m27/installer-mode" ] || fail "installer-mode marker still present on the copy"
# the installer app was running while / was copied, so loginwindow would reopen it at the first login (it then
# shows "only runs from the USB stick"): the installed system gets neither the app nor its saved window state
run /bin/rm -rf "$DST/usr/local/m27/M27Installer.app"
for st in "$DST"/Users/*/Library/Saved\ Application\ State/*M27Installer*; do
  [ -e "$st" ] && run /bin/rm -rf "$st"
done
# the stick hides "disk not readable" dialogs (DiskArbitrationAgent disabled for uid 501, see fix-usb/pay/apply.sh);
# the installed system gets the agent back (the "not readable" alert itself stays off, fix273du)
DU="$DST/private/var/db/com.apple.xpc.launchd/disabled.501.plist"
if [ "$DRY" = 1 ]; then
  echo "m27inst: + PlistBuddy -c 'Delete :com.apple.DiskArbitrationAgent' $DU"
elif [ -f "$DU" ] && /usr/libexec/PlistBuddy -c "Print :com.apple.DiskArbitrationAgent" "$DU" >/dev/null 2>&1; then
  /usr/libexec/PlistBuddy -c "Delete :com.apple.DiskArbitrationAgent" "$DU" >/dev/null 2>&1 \
    && log "re-enabled DiskArbitrationAgent on the copy" || log "WARNING: could not re-enable DiskArbitrationAgent on the copy"
fi
# a test stick can have autologin (built with M27_AUTOLOGIN=1, so that the installer app starts by itself): the
# installed system never logs in by itself, it stops at the login window and the account password is typed there
LW="$DST/Library/Preferences/com.apple.loginwindow.plist"
if [ "$DRY" = 1 ]; then
  echo "m27inst: + rm -f $DST/private/etc/kcpassword; PlistBuddy -c 'Delete :autoLoginUser' $LW"
else
  /bin/rm -f "$DST/private/etc/kcpassword"
  for k in autoLoginUser autoLoginUserScreenLocked; do
    if [ -f "$LW" ] && /usr/libexec/PlistBuddy -c "Print :$k" "$LW" >/dev/null 2>&1; then
      /usr/libexec/PlistBuddy -c "Delete :$k" "$LW" >/dev/null 2>&1 \
        && log "removed $k from the copy (the installed system stops at the login window)" || log "WARNING: could not remove $k from the copy"
    fi
  done
fi
log "root copy done after $(( $(/bin/date +%s) - START )) s"

# ---------------------------------------------------------------- d. ESP
# Raw copy: on m27 FAT mounts go through FSKit (msdos.appex) and are not reliable (EBUSY / no module), so the
# FAT volumes are never mounted. The stick ESP is imaged, the boot-uuid inside anathema/xargs.txt is patched in
# place (a UUID is always 36 bytes, so no FAT metadata changes), and the image is written to the target ESP.
log "ESP: $STICK_ESP (stick) -> $TGT_ESP (target), raw copy, FAT is never mounted"
UUID_RE='boot-uuid=[0-9A-Fa-f-]\{36\}'
if [ "$DRY" = 1 ]; then
  echo "m27inst: + dd if=/dev/r$STICK_ESP of=<tmp image> bs=1m"
  echo "m27inst: + patch every boot-uuid=<36 chars> in the image to boot-uuid=$NEW_UUID (same length, in place)"
  echo "m27inst: + dd if=<tmp image> of=/dev/r$TGT_ESP bs=1m, then md5 readback of the written range"
else
  [ "${#NEW_UUID}" = 36 ] || fail "new volume UUID '$NEW_UUID' is not 36 characters"
  SRC_SZ=$(pget TotalSize "/dev/$STICK_ESP"); TGT_SZ=$(pget TotalSize "/dev/$TGT_ESP")
  [ -n "$SRC_SZ" ] && [ -n "$TGT_SZ" ] || fail "cannot read ESP sizes (stick '$SRC_SZ', target '$TGT_SZ')"
  [ "$TGT_SZ" -ge "$SRC_SZ" ] || fail "target ESP ($TGT_SZ bytes) is smaller than the stick ESP ($SRC_SZ bytes)"
  [ $((SRC_SZ % 512)) = 0 ] || fail "stick ESP size $SRC_SZ is not a multiple of 512"
  /usr/sbin/diskutil unmount force "/dev/$STICK_ESP" >/dev/null 2>&1
  /usr/sbin/diskutil unmount force "/dev/$TGT_ESP" >/dev/null 2>&1
  IMG=$(/usr/bin/mktemp /private/var/tmp/m27esp.XXXXXX) || fail "mktemp"
  /bin/dd if="/dev/r$STICK_ESP" of="$IMG" bs=1m 2>/dev/null || { /bin/rm -f "$IMG"; fail "cannot read /dev/r$STICK_ESP"; }
  [ "$(/usr/bin/stat -f %z "$IMG")" = "$SRC_SZ" ] || { /bin/rm -f "$IMG"; fail "stick ESP image is $(/usr/bin/stat -f %z "$IMG") bytes, expected $SRC_SZ"; }
  /usr/bin/grep -q -a 'BOOTX64 EFI' "$IMG" || { /bin/rm -f "$IMG"; fail "stick ESP has no EFI/BOOT/BOOTX64.EFI"; }
  /usr/bin/grep -q -a 'XARGS   TXT' "$IMG" || { /bin/rm -f "$IMG"; fail "stick ESP has no anathema/xargs.txt"; }
  OFFS=$(/usr/bin/grep -a -b -o "$UUID_RE" "$IMG" | /usr/bin/cut -d: -f1)
  [ -n "$OFFS" ] || { /bin/rm -f "$IMG"; fail "no boot-uuid=<uuid> found on the stick ESP"; }
  for off in $OFFS; do
    at=$(/bin/dd if="$IMG" bs=1 skip="$off" count=46 2>/dev/null)
    case $at in boot-uuid=*) ;; *) /bin/rm -f "$IMG"; fail "boot-uuid offset $off does not point at boot-uuid= ('$at')" ;; esac
    log "boot-uuid at byte $off: ${at#boot-uuid=} -> $NEW_UUID"
    printf '%s' "$NEW_UUID" | /bin/dd of="$IMG" bs=1 seek=$((off + 10)) conv=notrunc 2>/dev/null \
      || { /bin/rm -f "$IMG"; fail "cannot patch boot-uuid at $off"; }
  done
  LEFT=$(/usr/bin/grep -a -o "$UUID_RE" "$IMG" | /usr/bin/grep -v -c "boot-uuid=$NEW_UUID")
  [ "$LEFT" = 0 ] || { /bin/rm -f "$IMG"; fail "$LEFT boot-uuid values left unpatched"; }
  [ "$(/usr/bin/stat -f %z "$IMG")" = "$SRC_SZ" ] || { /bin/rm -f "$IMG"; fail "ESP image size changed while patching"; }
  /bin/dd if="$IMG" of="/dev/r$TGT_ESP" bs=1m 2>/dev/null || { /bin/rm -f "$IMG"; fail "cannot write /dev/r$TGT_ESP"; }
  /bin/sync
  WANT=$(/sbin/md5 -q "$IMG")
  GOT=$(/bin/dd if="/dev/r$TGT_ESP" bs=1m count=$(( (SRC_SZ + 1048575) / 1048576 )) 2>/dev/null | /usr/bin/head -c "$SRC_SZ" | /sbin/md5 -q)
  /bin/rm -f "$IMG"
  [ "$GOT" = "$WANT" ] || fail "target ESP readback differs (md5 $GOT, want $WANT)"
  log "ESP written and verified ($SRC_SZ bytes, md5 $WANT)"
fi

# ---------------------------------------------------------------- e. done
run /bin/sync
log "total $(( $(/bin/date +%s) - START )) s"
log DONE
exit 0
