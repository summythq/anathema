#!/bin/sh
# usage: s.sh "cmd1" "cmd2" ... : run vm.py commands on the KVM host; "shot NAME" also copies the picture back
H=${SWEEP_HOST:?set SWEEP_HOST, the KVM host}; D=${SWEEP_DIR:?set SWEEP_DIR, the work folder on the host}; L="$(cd "$(dirname "$0")/.." && pwd)"
for c in "$@"; do
  case "$c" in
    sleep*) $c ;;
    *) ssh "$H" "cd $D && python3 vm.py $c" ;;
  esac
  case "$c" in shot\ *) scp -q "$H:$D/shots/${c#shot }.png" "$L/shots/" ;; esac
done
