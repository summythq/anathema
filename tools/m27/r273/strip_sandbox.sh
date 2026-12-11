#!/bin/sh
# Re-sign recompiled builds ad hoc without com.apple.security.app-sandbox, keeping every other entitlement and the
# identifier. The VM's sandbox traps in libsystem_secinit's initializer (SIGILL before main), so any sandboxed
# swapped-in binary must lose that key. usage: strip_sandbox.sh FILE...
for f in "$@"; do
	id=$(codesign -dv "$f" 2>&1 | sed -n 's/^Identifier=//p')
	e=$(mktemp); codesign -d --entitlements - --xml "$f" 2>/dev/null > "$e"
	python3 -c "import plistlib,sys; p=sys.argv[1]; d=plistlib.load(open(p,'rb')); print(sys.argv[2], 'had sandbox:', d.pop('com.apple.security.app-sandbox', None)); plistlib.dump(d, open(p,'wb'))" "$e" "$f"
	codesign -f -s - -i "$id" --entitlements "$e" "$f" 2>&1 | grep -v 'replacing existing'
	rm -f "$e"
done
