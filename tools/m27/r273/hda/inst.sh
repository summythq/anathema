#!/bin/sh
#INST-M27
# install-helper script (vm.sh inst): adds the m27.hda probe to the target volume
exec > /dev/console 2>&1
say() { echo "inst: $*"; }
R=$(echo "$1" | /usr/bin/sed "s#/dev/disk#/dev/rdisk#")
MP=/Volumes/M27
i=0
while [ ! -d "$MP/." ] && [ $i -lt 30 ]; do /usr/sbin/diskutil mount M27 2>&1; /bin/sleep 4; i=$((i + 1)); done
[ -d "$MP" ] || { say "DONE FAIL"; exit 1; }
/usr/sbin/diskutil enableOwnership "$MP" 2>&1
/bin/mkdir -p "$MP/usr/local/aot" "$MP/Library/LaunchDaemons"
# probe.sh sits at KiB 64 of this disk
/bin/dd if="$R" bs=1024 skip=64 count=64 2>/dev/null | /usr/bin/tr -d '\000' > "$MP/usr/local/aot/hda.sh"
/bin/cat > "$MP/Library/LaunchDaemons/m27.hda.plist" <<'PL'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>Label</key><string>m27.hda</string>
<key>ProgramArguments</key><array><string>/bin/sh</string><string>/usr/local/aot/hda.sh</string></array>
<key>RunAtLoad</key><true/>
</dict></plist>
PL
/usr/sbin/chown 0:0 "$MP/usr/local/aot/hda.sh" "$MP/Library/LaunchDaemons/m27.hda.plist"
/bin/chmod 644 "$MP/Library/LaunchDaemons/m27.hda.plist"
/bin/ls -l "$MP/usr/local/aot/hda.sh" "$MP/Library/LaunchDaemons/m27.hda.plist"
/bin/sync
say "DONE"
