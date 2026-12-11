#!/bin/sh
#INST-M27
# diagnostic pass: in the Tahoe recovery environment (whose GUI draws on this kernel), print CoreDisplay's log
exec > /dev/console 2>&1
say() { echo "tdiag: $*"; }
say "start $(date)"
i=0; while ! /bin/ps -axo comm | /usr/bin/grep -q WindowServer && [ $i -lt 60 ]; do /bin/sleep 2; i=$((i+1)); done
/bin/sleep 40
/bin/ps -axo pid,etime,comm | /usr/bin/grep -E "WindowServer|Language|Installer" | /usr/bin/grep -v grep | /usr/bin/sed "s/^/tdiag: ps /"
/usr/sbin/ioreg -l -w0 -r -c IOFramebuffer -d 1 2>/dev/null | /usr/bin/grep '"IOFBConfig"' | /usr/bin/cut -c1-300 | /usr/bin/sed "s/^/tdiag: fb /"
/usr/bin/log show --last 5m --style compact --predicate 'subsystem == "com.apple.CoreDisplay"' 2>&1 | /usr/bin/grep -v -E "^Timestamp|^Filtering|^[[:space:]]+[0-9]+[[:space:]]|Triage|LER|AddMainOffline" | /usr/bin/head -60 | /usr/bin/cut -c1-220 | /usr/bin/sed "s/^/tdiag: cd /"
say "DONE"
exit 0
