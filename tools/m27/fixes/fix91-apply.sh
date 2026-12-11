#!/bin/sh
# fix91: diag only. After autologin (fix89) Dock, Finder and SystemUIServer never run (gui/501 runs=0; their
# KeepAlive is AfterInitialDemand, so loginwindow has to ask for them). Log loginwindow's own steps since boot and
# sample it once the session is up, to see where its post-login sequence stops. revert: fix90's m27diag.sh.
MP=$1; W=$(dirname $0)
/bin/cp $W/m27diag.sh $MP/usr/local/bin/m27diag.sh && echo "m27diag.sh installed"
/bin/sync
