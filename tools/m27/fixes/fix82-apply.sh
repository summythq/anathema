#!/bin/sh
# Revert fix75: put Apple's own SecurityAgent back. With anxcsrint=1 in the stick's xargs.txt the loader tells
# userspace CSR_ALLOW_APPLE_INTERNAL, so SecurityAgent accepts our ad-hoc loginwindow without being patched, and
# authd's `identifier "com.apple.SecurityAgent" and anchor apple` check on the agent passes.
# revert: run fix75 again (and drop anxcsrint=1).
MP=$1; W=$(dirname $0)
S=$MP/System/Library/Frameworks/Security.framework/Versions/A
T=$S/MachServices/SecurityAgent.bundle/Contents/MacOS/SecurityAgent
if [ -f "$T.apple" ]; then
	/bin/cp -p "$T.apple" "$T" && /usr/sbin/chown root:wheel "$T" && /bin/chmod 755 "$T" && echo "restored Apple SecurityAgent"
else
	echo "no SecurityAgent.apple backup, SecurityAgent left as is"
fi
for f in "$T" "$S/XPCServices/authd.xpc/Contents/MacOS/authd" "$S/XPCServices/authorizationhost.bundle/Contents/MacOS/authorizationhost" "$S/MachServices/authorizationhost.bundle/Contents/MacOS/authorizationhost"; do
	[ -f "$f" ] && echo "md5 $(/sbin/md5 -q "$f") ${f##*/}"
done
/bin/cp $W/m27diag.sh $MP/usr/local/bin/m27diag.sh
/bin/sync
