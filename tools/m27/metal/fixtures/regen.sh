#!/bin/bash
# regen.sh OUTDIR: regenerates the AIR fixtures from msl/*.metal with Apple's compiler service, in a running Anathema
# macOS VM reached through Anthem (MACHINE, ANTHEM_WORK). The guest must have a Metal device for root's shell: the
# layer opted in (ANATHEMA_METAL=1 is set here) or the probe bundle (tools/m27/metal/probe, class D).
# AIRGEN: the airgen binary for macOS (build-macos.sh). The .air files are compiler output: never commit them.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
OUT=${1:?OUTDIR}
M=${MACHINE:-metalprobe}
: "${AIRGEN:?AIRGEN=<airgen for macOS>}"
mkdir -p "$OUT"
anthem adb "$M" "rm -rf /var/tmp/metalt1 && mkdir -p /var/tmp/metalt1/msl /var/tmp/metalt1/air" >/dev/null
anthem push "$M" "$AIRGEN" /var/tmp/metalt1/ >/dev/null
anthem push "$M" "$here"/msl/*.metal /var/tmp/metalt1/msl/ >/dev/null
anthem adb "$M" "ANATHEMA_METAL=1 /var/tmp/metalt1/airgen /var/tmp/metalt1/air /var/tmp/metalt1/msl/*.metal"
anthem adb "$M" "cd /var/tmp/metalt1/air && tar cf ../air.tar *.air" >/dev/null
anthem pull "$M" /var/tmp/metalt1/air.tar "$OUT/" >/dev/null
tar -C "$OUT" -xf "$OUT/air.tar" && rm "$OUT/air.tar"
ls "$OUT" | wc -l
