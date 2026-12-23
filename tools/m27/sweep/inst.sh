# guest, root: get apps out of their downloads without attaching a disk image
cd /tmp/7z; curl -sSL -o 7z.tar.xz https://www.7-zip.org/a/7z2301-mac.tar.xz; tar xf 7z.tar.xz; ls 7zz
D=/Users/ada/Downloads; ls -la $D
F=$D/firefox.dmg
for f in "$D/zen.macos-universal.dmg" "$F"; do n=$(basename "$f" | cut -c1-3); rm -rf /tmp/x-$n; ./7zz x -y -snld -o/tmp/x-$n "$f" >/tmp/x-$n.log 2>&1; echo "$n rc=$?"; tail -4 /tmp/x-$n.log; find /tmp/x-$n -maxdepth 3 -name "*.app"; done
rm -rf /tmp/x-iterm; ditto -xk $D/iTerm2.zip /tmp/x-iterm
for a in /tmp/x-*/*.app /tmp/x-*/*/*.app; do [ -d "$a" ] || continue; rm -rf "/Applications/$(basename "$a")"; ditto "$a" "/Applications/$(basename "$a")"; done
for a in /Applications/Zen*.app /Applications/Firefox.app /Applications/iTerm.app; do
  find "$a" -name "*:com.apple.*" -delete
  chown -R ada "$a"; echo "== $a"; codesign --verify --deep --strict "$a" 2>&1 | head -3; codesign -dv "$a" 2>&1 | grep -E "TeamIdentifier|flags"
  xattr -r -w com.apple.quarantine "0083;$(printf %x $(date +%s));Safari;" "$a"
  spctl --assess -vv "$a" 2>&1 | head -3
done
