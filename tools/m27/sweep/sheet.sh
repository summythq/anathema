#!/bin/sh
# usage: sheet.sh OUT.png NAME... : build a contact sheet on the KVM host and fetch it
H=${SWEEP_HOST:?set SWEEP_HOST, the KVM host}; D=${SWEEP_DIR:?set SWEEP_DIR, the work folder on the host}; O=$1; shift
A=""; for n in "$@"; do A="$A '$n'"; done; ssh "$H" "cd $D && python3 sheet.py sheet.png $A" && scp -q "$H:$D/sheet.png" "$O"
