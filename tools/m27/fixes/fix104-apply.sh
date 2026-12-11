#!/bin/sh
# fix104: boot190/191 show coreaudiod (~25% cpu) spinning in BTAudioHALPlugin's xpc event handler, re-looking-up a
# bluetooth service through launchd (~50% cpu), so a 1-vCPU guest starves lsd and loginwindow never opens Dock/Finder.
# Moves BTAudioHALPlugin out of the HAL plug-in dirs (to /usr/local/disabled) and installs the fix103 diag plus a
# bluetooth ps line. revert: move the bundle back from /usr/local/disabled.
MP=$1; W=$(dirname $0)
/bin/mkdir -p $MP/usr/local/disabled
for p in $(/usr/bin/find $MP/System/Library/Audio $MP/Library/Audio -maxdepth 4 -name "BTAudioHALPlugin*" 2>/dev/null); do
	/bin/mv "$p" $MP/usr/local/disabled/ && echo "moved $p"
done
/bin/ls $MP/usr/local/disabled
/bin/cp $W/m27diag.sh $MP/usr/local/bin/m27diag.sh && echo "m27diag.sh installed"
/bin/sync
