#!/bin/sh
# fix273x: the 11 sandboxed wallpaper extensions (27.3's own x86_64 slices, thinned on the host) re-signed ad hoc without
# com.apple.security.app-sandbox by strip_sandbox.sh. b273z: every extension still dies with SIGILL right after start,
# the same libsystem_secinit trap fix273k removed from WallpaperAgent. Originals are kept as X.sandboxed.
# revert: mv X.sandboxed X for each path in list. The fix273w probe stays installed.
MP=$1; W=$(dirname $0); ok=0; miss=0
while IFS='	' read -r R F; do
	D="$MP/$R"
	if [ ! -f "$D" ]; then echo "missing $R"; miss=$((miss+1)); continue; fi
	[ -f "$D.sandboxed" ] || /bin/cp -p "$D" "$D.sandboxed"
	M=$(/usr/bin/stat -f %Lp "$D.sandboxed"); O=$(/usr/bin/stat -f %u:%g "$D.sandboxed")
	/bin/cp "$W/bin/$F" "$D.new" && /bin/chmod $M "$D.new" && /usr/sbin/chown $O "$D.new" && /bin/mv -f "$D.new" "$D" && ok=$((ok+1))
done < $W/list
/bin/cp $W/list $MP/usr/local/aot/list.fix273x
echo "fix273x: stripped $ok, missing $miss"
/bin/sync
