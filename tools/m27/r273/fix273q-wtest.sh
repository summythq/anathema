#!/bin/sh
# m27 27.3: where do the user tccd and the aerials wallpaper extension trap? (exccatch prints rip, cache slide, backtrace)
L=/var/tmp/m27diag.log; X=/usr/local/aot/exccatch
for i in $(/usr/bin/jot 60); do /usr/bin/pgrep -x Dock > /dev/null && break; /bin/sleep 5; done
/bin/sleep 30
echo "wt === exccatch at $(/bin/date +%T)" >> $L
/bin/launchctl asuser 501 /usr/bin/sudo -u anathema $X -t 20 /System/Library/PrivateFrameworks/TCC.framework/Support/tccd 2>&1 | /usr/bin/head -40 | /usr/bin/sed 's/^/wt tccd /' >> $L
A=/System/Library/ExtensionKit/Extensions/WallpaperAerialsExtension.appex/Contents/MacOS/WallpaperAerialsExtension
/bin/launchctl asuser 501 /usr/bin/sudo -u anathema $X -t 20 $A 2>&1 | /usr/bin/head -40 | /usr/bin/sed 's/^/wt aer /' >> $L
$X -t 10 /usr/bin/true 2>&1 | /usr/bin/sed 's/^/wt self /' >> $L
echo "wt === done" >> $L
