#!/bin/sh
#INST-M27
# test overlay for Anathema.app (run by the install helper VM, see mk.sh): MiB 1 = tar of the companion root files
# (45-companion.sh) plus the probe. Never part of a shipped image.
exec > /dev/console 2>&1
say() { echo "inst: $*"; }
say "start $(date)"
INST="$1"
R=$(echo "$INST" | /usr/bin/sed "s#/dev/disk#/dev/rdisk#")
MP=/Volumes/M27
i=0
while [ ! -d "$MP/." ] && [ $i -lt 30 ]; do /usr/sbin/diskutil mount M27 2>&1; /bin/sleep 4; i=$((i + 1)); done
[ -d "$MP" ] || { say "FAIL M27 not mounted"; say "DONE FAIL"; exit 1; }
/usr/sbin/diskutil enableOwnership "$MP" 2>&1
/bin/dd if="$R" bs=1m skip=1 count=@LEN@ 2>/dev/null | /usr/bin/tar -xpf - -C "$MP" 2>&1 | /usr/bin/tail -5
/usr/sbin/chown root:wheel "$MP/Library/LaunchDaemons/com.anathema.comptest.plist" "$MP/usr/local/bin/comptest.sh"
/bin/chmod 644 "$MP/Library/LaunchDaemons/com.anathema.comptest.plist"; /bin/chmod 755 "$MP/usr/local/bin/comptest.sh"
# crash reports on (the base image turned the reporters off; PR #123 keeps them on for every image)
for f in "$MP"/System/Library/LaunchDaemons/com.apple.ReportCrash.Root.plist.off "$MP"/System/Library/LaunchDaemons/com.apple.osanalytics.osanalyticshelper.plist.off "$MP"/System/Library/LaunchAgents/com.apple.ReportCrash*.plist.off; do
	[ -f "$f" ] && /bin/mv "$f" "${f%.off}" && say "on ${f#$MP/}"
done
# the test feed on the QEMU host (trust still comes from the signature)
U=$(/usr/bin/stat -f %u "$MP/Users/anathema" 2>/dev/null || echo 501)
P="$MP/Users/anathema/Library/Preferences/net.summyt.anathema.plist"
/bin/mkdir -p "$(/usr/bin/dirname "$P")"
/usr/bin/plutil -create xml1 "$P" 2>/dev/null || true
/usr/bin/plutil -replace UpdateFeedURL -string "http://10.0.2.2:8088/releases.json" "$P"
/usr/sbin/chown "$U":20 "$P"
/bin/sync
say "listing"; /bin/ls -la "$MP/Applications/Anathema.app/Contents/MacOS" "$MP/Library/Anathema" "$MP/Library/Anathema/Updates"
/bin/cat "$MP/Library/Anathema/install.json"
say "DONE $(date)"
exit 0
