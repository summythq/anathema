# guest, root: ad hoc re-sign iTerm without quarantine; install VLC from its image
pkill -x iTerm2; pkill -x VLC; A=/Applications/iTerm.app
xattr -r -d com.apple.quarantine $A; codesign -f -s - --deep $A 2>&1 | tail -2; codesign -dv $A 2>&1 | grep -E "Signature|flags"
launchctl asuser 501 sudo -u ada open $A; sleep 45; echo "iterm after ad hoc: $(pgrep -f $A/Contents/MacOS | head -1)"
rm -rf /tmp/x-vlc; /tmp/7z/7zz x -y -snld -o/tmp/x-vlc /Users/ada/Downloads/vlc.dmg >/tmp/x-vlc.log 2>&1; echo 7z rc=$?
V=$(find /tmp/x-vlc -maxdepth 3 -name VLC.app | head -1); echo "$V"; ditto "$V" /Applications/VLC.app; find /Applications/VLC.app -name "*:com.apple.*" -delete
chown -R ada /Applications/VLC.app; codesign --verify --deep --strict /Applications/VLC.app 2>&1 | head -2
xattr -r -w com.apple.quarantine "0083;$(printf %x $(date +%s));Safari;" /Applications/VLC.app
pkill -x iTerm2; launchctl asuser 501 sudo -u ada open /Applications/VLC.app; sleep 75; pgrep -lf VLC.app/Contents/MacOS | cut -c1-100
ls /Users/ada/Library/Logs/DiagnosticReports | grep -iE "vlc|zen|iterm"
