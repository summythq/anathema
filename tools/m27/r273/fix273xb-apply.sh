#!/bin/sh
# fix273xb: undo fix273x (ExtensionKit refuses extensions without app-sandbox: "not entitled to run in the App Sandbox";
# the sandbox is already a no-op from fix273m, so the key was never the trap), then install the excwatch probe from
# fix273za (other session: catches the wallpaper extensions' SIGILL in place).
MP=$1; W=$(dirname $0); n=0
while IFS='	' read -r R F; do D="$MP/$R"; [ -f "$D.sandboxed" ] && /bin/mv -f "$D.sandboxed" "$D" && n=$((n+1)); done < $MP/usr/local/aot/list.fix273x
echo "fix273xb: restored $n"
/bin/sh $W/apply-za.sh "$MP"
