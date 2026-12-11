#!/bin/sh
# runs in the 27.3 guest as root (LaunchDaemon m27.hda): what the audio stack sees, then play a system sound.
# Everything goes to the console (serial=3), so the QEMU serial log has it.
exec > /dev/console 2>&1
say() { echo "hda: $*"; }
T() { s=$1; shift; /usr/bin/perl -e 'alarm shift; exec @ARGV' "$s" "$@"; }
/bin/sleep 120
say "=== start $(/bin/date +%T)"
T 30 /usr/sbin/ioreg -r -c AnathemaHDADevice -w 0 | /usr/bin/grep -E '\+-o|IOAudio(Engine|Device|Stream|Control)[A-Za-z]*(Name|Description|State|UID)' | /usr/bin/head -30 | /usr/bin/sed 's/^/hda: reg /'
say "coreaudiod pid: $(/usr/bin/pgrep -x coreaudiod)"
T 60 /usr/sbin/system_profiler SPAudioDataType 2>&1 | /usr/bin/head -30 | /usr/bin/sed 's/^/hda: sp /'
say "afplay start $(/bin/date +%T)"
/usr/bin/afplay /System/Library/Sounds/Submarine.aiff 2>&1 | /usr/bin/sed 's/^/hda: afplay /' &
/bin/sleep 20
say "after 20s: afplay pid $(/usr/bin/pgrep -x afplay)"
T 20 /usr/sbin/ioreg -r -c AnathemaHDAEngine -d 1 -w 0 | /usr/bin/grep -E 'IOAudio(Engine|Sample)[A-Za-z]*' | /usr/bin/sed 's/^/hda: eng /'
for n in afplay coreaudiod; do
	p=$(/usr/bin/pgrep -x $n | /usr/bin/head -1)
	[ -n "$p" ] && T 60 /usr/bin/sample $p 2 -mayDie 2>&1 | /usr/bin/sed -n '/Call graph/,/Total number/p' | /usr/bin/head -90 | /usr/bin/cut -c1-200 | /usr/bin/sed "s/^/hda: sample $n /"
done
/usr/bin/pkill -x afplay
T 90 /usr/bin/log show --last 3m --style compact --predicate '(process == "coreaudiod" OR process == "afplay") AND messageType >= 16' 2>&1 | /usr/bin/tail -40 | /usr/bin/cut -c1-240 | /usr/bin/sed 's/^/hda: log /'
say "=== done $(/bin/date +%T)"
