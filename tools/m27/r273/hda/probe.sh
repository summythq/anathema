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
T 30 /usr/bin/afplay -v 1 /System/Library/Sounds/Submarine.aiff 2>&1 | /usr/bin/sed 's/^/hda: afplay /'
say "afplay rc=$? $(/bin/date +%T)"
T 60 /usr/bin/log show --last 5m --style compact --predicate 'process == "coreaudiod" OR process == "afplay" OR eventMessage CONTAINS "AnathemaHDA"' 2>&1 | /usr/bin/grep -i -E 'error|fail|hda|IOAudio|device' | /usr/bin/tail -40 | /usr/bin/cut -c1-220 | /usr/bin/sed 's/^/hda: log /'
say "=== done $(/bin/date +%T)"
