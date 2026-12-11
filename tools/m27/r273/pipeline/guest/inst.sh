#!/bin/sh
#INST-M27
# m27 pipeline install script. Runs as root in the install helper guest (the Tahoe recovery-style root on
# ws_inst.img, started by its diag.sh hook, which runs MiB 0 of the INST disk when it starts with #INST-M27).
# INST disk layout (all MiB aligned, offsets filled in by 60-inst.sh):
#   MiB 0            this script
#   @MAIN_MB@        the 27.3 x86_64 root tar (build_root.py)                    @MAIN_LEN@ MiB
#   @OVL_MB@         Tahoe stand-ins, second batch (build_overlay.py)             @OVL_LEN@ MiB
#   @SIG_MB@         re-signed stand-ins (build_signed.py)                        @SIG_LEN@ MiB
#   @PAY_MB@         payload: patched caches, generated binaries, apply.sh       @PAY_LEN@ MiB
# The TARGET disk is a blank APFS volume named M27 made on the Mac (erasing in the guest fails: device busy).
exec > /dev/console 2>&1
say() { echo "inst: $*"; }
say "start $(date)"
INST="$1"
R=$(echo "$INST" | /usr/bin/sed "s#/dev/disk#/dev/rdisk#")
# portable hook (60-target-portable.sh): a prep_target script at KiB 512..768 of the install image erases the one
# blank target disk. In the Mac flow that region is zeros, so this runs an empty script.
/bin/dd if="$R" bs=1024 skip=512 count=256 2>/dev/null | /usr/bin/tr -d '\000' | /bin/sh -s -- "$INST" || { say "prep_target FAILED"; say "DONE FAIL"; exit 1; }
MP=/Volumes/M27
i=0
while [ ! -d "$MP/." ] && [ $i -lt 30 ]; do /usr/sbin/diskutil mount M27 2>&1; /bin/sleep 4; i=$((i + 1)); done
[ -d "$MP" ] || { say "FAIL M27 not mounted"; say "DONE FAIL"; exit 1; }
/usr/sbin/diskutil enableOwnership "$MP" 2>&1
/sbin/mount | /usr/bin/grep M27
seg() { # name startMiB lenMiB
	say "untar $1 $(date)"
	/bin/dd if="$R" bs=1m skip=$2 count=$3 2>/dev/null | /usr/bin/tar -xpf - -C "$MP" 2>&1 | /usr/bin/tail -20
}
seg main @MAIN_MB@ @MAIN_LEN@
seg overlay @OVL_MB@ @OVL_LEN@
seg signed @SIG_MB@ @SIG_LEN@
say "payload $(date)"
# The payload is unpacked on the target itself (the helper's own disk has no room for 6.7 GB). The stock x86 caches
# go first: the payload's patched ones replace them and are moved into place, so the space is only needed once.
for c in "$MP"/System/Library/dyld/dyld_shared_cache_x86_64 "$MP"/System/Library/dyld/dyld_shared_cache_x86_64.0[1-6] \
	"$MP"/System/DriverKit/System/Library/dyld/dyld_shared_cache_x86_64 "$MP"/System/DriverKit/System/Library/dyld/dyld_shared_cache_x86_64.symbols; do
	/bin/rm -f "$c"
done
W=$MP/private/var/m27pay; /bin/rm -rf "$W"; /bin/mkdir -p "$W"
/bin/df -h "$MP" | /usr/bin/tail -1
/bin/dd if="$R" bs=1m skip=@PAY_MB@ count=@PAY_LEN@ 2>/dev/null | /usr/bin/tar -xpf - -C "$W" 2>&1 | /usr/bin/tail -5
/bin/sh "$W/apply.sh" "$MP" 2>&1 | /usr/bin/sed 's/^/apply: /'
/bin/rm -rf "$W"   # holds the credential hashes: not left on the target
/bin/sync
say "UUID $(/usr/sbin/diskutil info "$MP" | /usr/bin/sed -n 's/.*Volume UUID: *//p')"
/bin/df -h "$MP"
say "DONE $(date)"
exit 0
