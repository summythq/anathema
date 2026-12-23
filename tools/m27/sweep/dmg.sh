# run in the guest as root: what "error code 150" from a disk image is
F=/Users/ada/Downloads/zen.macos-universal.dmg
echo "== attach the download"; hdiutil attach -nobrowse -verbose "$F" 2>&1 | grep -iE "error|fail|150|denied|DI_|entitle" | tail -15
echo "== log"; log show --last 2m --info --style compact 2>/dev/null | grep -iE "diskimage|hdiutil|DIHelper|code.?=?150|error 150|AppleDiskImage" | grep -iE "error|fail|150|denied|invalid|entitle|crash" | cut -c1-330 | tail -30
echo "== a disk image made here"; rm -f /tmp/own.dmg; hdiutil create -size 5m -fs HFS+ -volname OWN /tmp/own.dmg 2>&1 | tail -3; hdiutil attach -nobrowse /tmp/own.dmg 2>&1 | tail -3
echo "== services"; for s in com.apple.diskimagescontroller com.apple.diskimagesiod com.apple.diskimages2 com.apple.hdiejectd; do echo "$s:"; launchctl print system/$s 2>&1 | grep -E "state|last exit|path|Could not" | head -4; done
ls /System/Library/PrivateFrameworks/DiskImages2.framework/XPCServices/ /System/Library/PrivateFrameworks/DiskImages2.framework/Versions/A/XPCServices/ 2>/dev/null
echo "== kexts"; kmutil showloaded 2>/dev/null | grep -iE "diskimage|quarantine|DIIO" | cut -c50-160
