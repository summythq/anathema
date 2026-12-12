#!/bin/bash
# Builds the install-helper disk (ws_inst.img) from the user's own Tahoe 26.7.3 (25G342) installer, on a Mac, with the
# helper's edits applied. It is what debian/mk_helper.sh can't do (Linux cannot write APFS) and what tools/images/patchroot2.sh
# did by booting a throwaway VM: no VM, and no root.
#   mk_helper_mac.sh OUT.img
# 1. base.apfs: Apple's x86_64 recovery BaseSystem of the installer, unmodified (`anathema-media basesystem-extract`).
# 2. The container is attached without mounting (hdiutil, raw image) and only its role-1 volume "macOS Base System" is
#    mounted, at a private mount point, with ownership ignored (that is the default of a non-root mount, and the
#    only way a non-root user may write root-owned files).
# 3. The edits patchroot2.sh makes inside the VM, applied to that mount:
#      /usr/bin/pmset                                       stub that exits 0
#      com.apple.WindowServer.plist, com.apple.audiomxd.plist   _Conclave stripped (launchd then imports them)
#      /usr/local/bin/diag.sh                               tools/m27/hook_diag.sh: runs MiB 0 of the INST disk when it
#                                                           starts with #INST-M27 (guest/inst.sh)
#      /System/Library/LaunchDaemons/com.anathema.diag.plist   launches diag.sh at boot
#    The GPU payload wiring of patchroot2.sh (com.anathema.payload.plist, mountpayload.sh, /usr/local/anathema-payload,
#    the /usr/share/nvfw link) is left out: nothing in the install flow (guest/inst.sh, guest/apply.sh) uses it, it
#    only serves GPU passthrough boots of the helper. WITH_GPU_PAYLOAD=1 adds it for an exact copy of the original.
#    The /Library/GPUBundles and /Library/NullMoth links of patchroot2.sh are skipped either way: /Library points into
#    System/Volumes/Data, which the recovery root doesn't have, so they never existed in the original either.
# 4. Unmount, detach. Files made through that mount are stored with the owner 99:99 ("unknown"), not root, and
#    without root a chown is refused. apfs_chown.py rewrites the owner of exactly those inodes in the unmounted
#    container, to what the original has: root:wheel, root:admin under /usr/local (a file made by root gets the
#    group of its directory, and /usr is root:admin).
# 5. The edited container is checked against base.apfs: fsmanifest (anathema-media) and the owners (apfs_chown.py dump)
#    must differ in exactly the edited paths, and the new inodes must have the owners above.
# 6. gpt_wrap.py makes the GPT disk of mk_helper.sh: p1 "ESP" (FAT32, 200 MiB, empty: the stick boots, not this disk),
#    p2 "anathema-root" (type AF0A, the container).
# Env: TAHOE        installer: SharedSupport.dmg, InstallAssistant.pkg, Install macOS.app, an https URL of the pkg, or
#                   "apple" (as 10-tahoe.sh)
#      BASE_APFS    an already extracted raw APFS container; skips the extraction (TAHOE not needed)
#      MEDIA        the anathema-media binary (default: target/release/anathema-media in this repo)
#      WORK         dir for base.apfs (the cache, kept) and the scratch dir (default: next to OUT.img)
#      WITH_GPU_PAYLOAD=1   also wire the GPU payload, see 3.
#      REF_APFS     a reference container (the original helper's APFS): its manifest is diffed against the result
#      KEEP_WORK=1  keep the scratch dir (edited container, manifests)
# Needs: macOS, python3, anathema-media. No sgdisk, mtools or sudo.
set -euo pipefail
OUT=${1:?usage: mk_helper_mac.sh OUT.img}
D=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
M27T=$(cd "$D/../.." && pwd)                      # tools/m27
REPO=$(cd "$D/../../../.." && pwd)
MEDIA=${MEDIA:-$REPO/target/release/anathema-media}
OUTDIR=$(cd "$(dirname "$OUT")" && pwd); OUT=$OUTDIR/$(basename "$OUT")
WORK=${WORK:-$OUTDIR}
ESP_MB=200
log() { printf '[%s] mk_helper_mac: %s\n' "$(date +%H:%M:%S)" "$*" >&2; }
die() { log "ERROR: $*"; exit 1; }

[ "$(uname -s)" = Darwin ] || die "this needs macOS (hdiutil, diskutil); on Linux use debian/mk_helper.sh"
[ "$(id -u)" != 0 ] || die "run as your normal user, not root: the mount must be the user's, the owners are fixed afterwards"
for t in hdiutil diskutil python3 plutil; do command -v $t >/dev/null || die "$t is needed"; done
[ -x "$MEDIA" ] || die "$MEDIA missing: cargo build --release -p anathema-media"
for f in "$M27T/hook_diag.sh" "$D/apfs_chown.py" "$D/gpt_wrap.py"; do [ -f "$f" ] || die "$f is missing"; done
if [ -n "${WITH_GPU_PAYLOAD:-}" ]; then
	for f in "$REPO/tools/mountpayload.sh" "$REPO/tools/payload.plist"; do [ -f "$f" ] || die "$f is missing"; done
fi

# --- 1. the stock container
APFS=${BASE_APFS:-$WORK/base.apfs}
if [ -z "${BASE_APFS:-}" ] && [ ! -f "$APFS" ]; then
	[ -n "${TAHOE:-}" ] || die "set TAHOE to the Tahoe 26.7.3 installer (or BASE_APFS to the extracted container)"
	case "$TAHOE" in
		apple) DMG=$WORK/dl/SharedSupport.dmg
			[ -f "$DMG.ok" ] || { python3 -I "$D/fetch_apple.py" 25G342 --dest "$WORK/dl" ${ACCEPT_APPLE_LICENSE:+--accept-license} && : > "$DMG.ok"; } ;;
		http://*|https://*) DMG=$WORK/dl/SharedSupport.dmg; mkdir -p "$WORK/dl"
			[ -f "$DMG.ok" ] || { python3 "$D/xar_member.py" "$TAHOE" SharedSupport.dmg --out "$DMG" && : > "$DMG.ok"; } ;;
		*) DMG=$TAHOE ;;
	esac
	rm -f "$APFS.part"
	"$MEDIA" basesystem-extract --dmg "$DMG" --out "$APFS.part" --build 25G342
	mv "$APFS.part" "$APFS"
fi
[ "$(dd if="$APFS" bs=1 skip=32 count=4 2>/dev/null)" = NXSB ] || die "$APFS is not an APFS container"

# --- scratch dir, and the cleanup that detaches whatever was attached, whatever happens
T=$(mktemp -d "$WORK/.mk_helper_mac.XXXXXX")
IMG=$T/helper.apfs
MNT=$T/mnt
DEV=
cleanup() {
	local rc=$? i=0
	set +e
	trap - EXIT
	while mount | grep -qF " on $MNT ("; do
		diskutil unmount "$MNT" >/dev/null 2>&1 || { [ $i -gt 3 ] && diskutil unmount force "$MNT" >/dev/null 2>&1; }
		i=$((i + 1)); [ $i -gt 8 ] && break; sleep 2
	done
	if [ -n "$DEV" ]; then
		hdiutil detach "$DEV" >/dev/null 2>&1 || hdiutil detach -force "$DEV" >/dev/null 2>&1
	fi
	if mount | grep -qF " on $MNT ("; then
		log "WARNING: $MNT is still mounted, leaving $T"
	elif [ -n "${KEEP_WORK:-}" ]; then
		log "scratch dir kept: $T"
	else
		rm -rf "$T"
	fi
	rm -f "$OUT.part"
	exit $rc
}
trap cleanup EXIT
trap 'exit 1' INT TERM HUP
mkdir "$MNT"
cp -c "$APFS" "$IMG" 2>/dev/null || cp "$APFS" "$IMG"      # a clone where the volume can, the base stays untouched

# --- 2. attach (no mount), mount the system volume alone
log "attaching $IMG"
PL=$(hdiutil attach -imagekey diskimage-class=CRawDiskImage -nomount -noverify -plist "$IMG" 2>"$T/attach.err") \
	|| die "hdiutil attach failed: $(cat "$T/attach.err")"
# every whole-disk node of the attach (the image's own, and the APFS container synthesized from it)
NODES=$(printf '%s' "$PL" | python3 -I -c '
import plistlib, re, sys
for e in plistlib.loads(sys.stdin.buffer.read())["system-entities"]:
    if re.fullmatch(r"/dev/disk[0-9]+", e.get("dev-entry", "")):
        print(e["dev-entry"][5:])
')
[ -n "$NODES" ] || die "no device in the hdiutil attach output"
DEV=/dev/$(printf '%s\n' "$NODES" | head -1)       # detached by the cleanup at the latest
SEL=
for i in 1 2 3 4 5 6 7 8 9 10; do
	# "<the image's disk> <its system volume>": the container whose physical store is one of our nodes
	SEL=$(diskutil apfs list -plist | python3 -I -c '
import plistlib, sys
for c in plistlib.loads(sys.stdin.buffer.read())["Containers"]:
    if c.get("DesignatedPhysicalStore") in sys.argv[1:]:
        for v in c["Volumes"]:
            if "System" in v.get("Roles", []):
                print(c["DesignatedPhysicalStore"], v["DeviceIdentifier"])
' $NODES)
	[ -n "$SEL" ] && break
	sleep 1
done
[ -n "$SEL" ] && [ "$(printf '%s\n' "$SEL" | wc -l)" -eq 1 ] || die "no single system volume in the container of $NODES"
DEV=/dev/${SEL%% *}
VOL=${SEL##* }
log "mounting /dev/$VOL (system volume of $DEV) at $MNT"
diskutil mount -mountPoint "$MNT" "$VOL" >/dev/null
mount -u -o noowners "$MNT" 2>/dev/null || true
mount | grep -F " on $MNT (" | grep -q noowners || die "the volume didn't mount with ownership ignored"

# --- 3. the edits of patchroot2.sh
R=$MNT
[ -f "$R/usr/bin/pmset" ] && [ -d "$R/System/Library/LaunchDaemons" ] || die "$R doesn't look like the recovery root"
# in place (not rm + create), so each file keeps its inode and root:wheel
printf '#!/bin/sh\nexit 0\n' > "$R/usr/bin/pmset"
chmod 755 "$R/usr/bin/pmset"
for f in com.apple.WindowServer.plist com.apple.audiomxd.plist; do
	P=$R/System/Library/LaunchDaemons/$f
	[ -f "$P" ] || die "$f is not in the volume"
	sed -e '/_Conclave/{N;d;}' "$P" > "$T/$f.new"
	cat "$T/$f.new" > "$P"
done
mkdir -p "$R/usr/local/bin"
cat "$M27T/hook_diag.sh" > "$R/usr/local/bin/diag.sh"
chmod 755 "$R/usr/local/bin/diag.sh"
cat > "$R/System/Library/LaunchDaemons/com.anathema.diag.plist" <<'EOF'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>Label</key>
	<string>com.anathema.diag</string>
	<key>ProgramArguments</key>
	<array>
		<string>/bin/sh</string>
		<string>/usr/local/bin/diag.sh</string>
	</array>
	<key>RunAtLoad</key>
	<true/>
	<key>KeepAlive</key>
	<false/>
</dict>
</plist>
EOF
chmod 644 "$R/System/Library/LaunchDaemons/com.anathema.diag.plist"
# path=uid:gid for every inode made above: the original has them root:admin in /usr/local (the group of /usr) and
# root:wheel in LaunchDaemons and /usr/share
OWN="/usr/local=0:80 /usr/local/bin=0:80 /usr/local/bin/diag.sh=0:80 /System/Library/LaunchDaemons/com.anathema.diag.plist=0:0"
# every path the edits change or add, for the check in step 5
CHANGED="/System/Library/LaunchDaemons/com.apple.WindowServer.plist /System/Library/LaunchDaemons/com.apple.audiomxd.plist /usr/bin/pmset"
if [ -n "${WITH_GPU_PAYLOAD:-}" ]; then
	mkdir -p "$R/usr/local/anathema-payload"
	rm -rf "$R/usr/share/nvfw"
	ln -s /usr/local/anathema-payload/usr-share-nvfw "$R/usr/share/nvfw"
	cat "$REPO/tools/mountpayload.sh" > "$R/usr/local/bin/mountpayload.sh"
	chmod 755 "$R/usr/local/bin/mountpayload.sh"
	cat "$REPO/tools/payload.plist" > "$R/System/Library/LaunchDaemons/com.anathema.payload.plist"
	chmod 644 "$R/System/Library/LaunchDaemons/com.anathema.payload.plist"
	OWN="$OWN /usr/local/anathema-payload=0:80 /usr/local/bin/mountpayload.sh=0:80 /System/Library/LaunchDaemons/com.anathema.payload.plist=0:0 /usr/share/nvfw=0:0"
fi
# what a mount leaves behind (the original's .fseventsd is the guest's, not this one)
rm -rf "$R/.fseventsd" "$R/.Spotlight-V100" "$R/.Trashes" "$R/.TemporaryItems" "$R/.DocumentRevisions-V100"
sync

# --- 4. unmount, detach, owners
log "unmounting, detaching"
i=0
until diskutil unmount "$MNT" >/dev/null 2>&1; do
	i=$((i + 1)); [ $i -gt 8 ] && { diskutil unmount force "$MNT" >/dev/null || die "can't unmount $MNT"; break; }
	sleep 2
done
i=0
until hdiutil detach "$DEV" >/dev/null 2>&1; do
	i=$((i + 1)); [ $i -gt 8 ] && { hdiutil detach -force "$DEV" >/dev/null || die "can't detach $DEV"; break; }
	sleep 2
done
DEV=
# shellcheck disable=SC2086
python3 -I "$D/apfs_chown.py" chown "$IMG" $OWN

# --- 5. the edited container differs from the stock one in exactly the edits
log "checking against $(basename "$APFS")"
manifest() { "$MEDIA" fsmanifest "$1" | LC_ALL=C sort; }
paths() { grep '^[<>] ' | sed -e 's/^[<>] //' | cut -f1 | LC_ALL=C sort -u; }
manifest "$APFS" > "$T/base.manifest"
manifest "$IMG" > "$T/new.manifest"
ADDED="/System/Library/LaunchDaemons/com.anathema.diag.plist /usr/local /usr/local/bin /usr/local/bin/diag.sh"
if [ -n "${WITH_GPU_PAYLOAD:-}" ]; then
	ADDED="$ADDED /usr/local/anathema-payload /usr/local/bin/mountpayload.sh /System/Library/LaunchDaemons/com.anathema.payload.plist /usr/share/nvfw"
fi
# shellcheck disable=SC2086
WANT=$(printf '%s\n' $ADDED $CHANGED | LC_ALL=C sort)
diff "$T/base.manifest" "$T/new.manifest" > "$T/manifest.diff" || true
[ "$(paths < "$T/manifest.diff")" = "$WANT" ] || { cat "$T/manifest.diff" | cut -c1-200; die "the edited container differs from the stock one in more or other paths than the edits (above)"; }
python3 -I "$D/apfs_chown.py" dump "$APFS" | LC_ALL=C sort > "$T/base.owners"
python3 -I "$D/apfs_chown.py" dump "$IMG" | LC_ALL=C sort > "$T/new.owners"
diff "$T/base.owners" "$T/new.owners" > "$T/owners.diff" || true
# shellcheck disable=SC2086
[ "$(grep '^>' "$T/owners.diff" | paths)" = "$(printf '%s\n' $ADDED | LC_ALL=C sort)" ] || { cat "$T/owners.diff"; die "owners changed in other paths than the added ones"; }
grep '^<' "$T/owners.diff" && die "an owner of a stock file changed"
for s in $OWN; do
	got=$(awk -F'\t' -v p="${s%=*}" '$1 == p { print $2 ":" $3 }' "$T/new.owners")
	[ "$got" = "${s##*=}" ] || die "${s%=*} is owned by $got, wanted ${s##*=}"
done
grep '^>' "$T/owners.diff" | sed -e 's/^> //' | cut -f1-3 | tr '\t' ' ' | sed -e 's/^/  /' >&2
log "edits: $(echo $CHANGED | wc -w | tr -d ' ') files changed, $(echo $ADDED | wc -w | tr -d ' ') added, owners fixed, nothing else differs"
if [ -n "${REF_APFS:-}" ]; then
	manifest "$REF_APFS" > "$T/ref.manifest"
	diff "$T/ref.manifest" "$T/new.manifest" | cut -c1-240 > "$T/ref.diff" || true
	log "manifest diff, $(basename "$REF_APFS") (<) against the result (>): $(grep -c '^[<>]' "$T/ref.diff") lines"
	cat "$T/ref.diff"
fi

# --- 6. the GPT disk
log "writing the GPT disk"
# (newfs_msdos won't format a plain file; hdiutil makes the raw FAT32 volume, as a CD/DVD master = raw blocks)
hdiutil create -size ${ESP_MB}m -fs "MS-DOS FAT32" -layout NONE -type UDTO -volname ESP "$T/esp" >/dev/null 2>"$T/esp.err" \
	|| die "hdiutil create failed: $(cat "$T/esp.err")"
python3 -I "$D/gpt_wrap.py" "$OUT.part" --apfs "$IMG" --esp "$T/esp.cdr" --esp-mib $ESP_MB
mv -f "$OUT.part" "$OUT"
log "$OUT: the helper edits are applied"
