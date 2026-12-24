#!/bin/bash
# The whole m27 27.3 pipeline, in order. Steps skip work that is already done where they can.
# usage: TAHOE=/path/to/Install\ macOS\ Tahoe.app ./run.sh [FROM]   e.g. ./run.sh 50 to restart at 50-payload
# macOS host: the Mac steps below. Linux host (docs/m27-linux.md): the -portable steps, then INSTALL=host (default: the
# APFS container is written on the host by 81/82, no macOS guest) or INSTALL=guest (60/80: install helper or your VM).
set -euo pipefail
cd "$(dirname "$0")"
FROM=${1:-00}; export FROM
. ./config.sh
if [ "$(uname -s)" != Linux ]; then
	STEPS="00-preflight 10-tahoe 20-exports 30-root 40-aot 50-payload 60-target 70-stick 80-install 90-boot"
elif [ "$INSTALL" = host ]; then   # 70 after 82: 81 wrote $WORK/target_uuid, so the stick gets its boot-uuid directly
	STEPS="00-preflight 05-src-portable 10-tahoe-portable 20-exports-portable 30-root-portable 40-aot-portable 50-payload-portable 81-install-host 82-disk-host 70-stick-portable 90-boot"
elif [ "$INSTALL" = guest ]; then
	STEPS="00-preflight 05-src-portable 10-tahoe-portable 20-exports-portable 30-root-portable 40-aot-portable 50-payload-portable 60-target-portable 70-stick-portable 80-install 70-stick-portable:--set-uuid 83-trust-cache-guest 90-boot"
else die "INSTALL=$INSTALL (host or guest)"; fi
go=0
for s in $STEPS; do
	[ "${s:0:2}" = "${FROM:0:2}" ] && go=1
	[ $go = 1 ] || continue
	echo "=== $s"; ./${s%%:*}.sh $(case $s in *:*) echo "${s#*:}";; esac)
done
[ $go = 1 ] || die "no step $FROM in: $STEPS"
C=$WORK/credentials
echo
if [ "$M27_AUTOLOGIN" = 1 ]; then
	echo "macOS 27.3 login (AUTOLOGIN is on: this is a test build and logs in by itself; keep these, the installed system uses them):"
else
	echo "macOS 27.3 login (autologin is off: the system stops at the login window, type this password there; keep these):"
fi
echo "  account:  $(cat "$C/user")"
echo "  password: $(cat "$C/password")    (also in $C/password, readable only by you)"
