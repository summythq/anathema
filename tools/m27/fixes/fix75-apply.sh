#!/bin/sh
# SecurityAgent (27 x86_64) refuses loginwindow: "Unapproved caller ... may only be invoked by Apple software"
# (our loginwindow is the DSMOS-decrypted Tahoe build, ad-hoc signed). Its caller check returns trusted when
# csr_check(CSR_ALLOW_APPLE_INTERNAL) passes ("AI - ignoring caller's signature"); make that branch
# unconditional: je at 0x100002102 (74 35) -> jmp (eb 35). Same binary otherwise, ad-hoc signed with its own
# entitlements. Original kept as SecurityAgent.apple; revert: move it back.
MP=$1; W=$(dirname $0)
T="$MP/System/Library/Frameworks/Security.framework/Versions/A/MachServices/SecurityAgent.bundle/Contents/MacOS/SecurityAgent"
echo "current SecurityAgent: $(/bin/ls -la "$T" | /usr/bin/awk '{print $5}') bytes"
[ -f "$T.apple" ] || /bin/cp -p "$T" "$T.apple"
/bin/cp $W/SecurityAgent "$T" && /bin/chmod 755 "$T" && /usr/sbin/chown root:wheel "$T" && echo "installed trusting SecurityAgent"
/bin/cp $W/m27diag.sh $MP/usr/local/bin/m27diag.sh
/bin/sync
