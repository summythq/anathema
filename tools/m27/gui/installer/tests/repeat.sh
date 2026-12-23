#!/bin/bash
# repeat.sh TEST-UI FAKE-CORE N OUT [TEST]: runs one UI test N times, eight at once on ONE processor, so every picture takes
# long: that is how clicks that get lost on a slow PC are found. TEST-UI and FAKE-CORE are the programs `cargo test --release
# --no-run` built (ui-*, anathema-fake-core). OUT is a new folder. Prints how many failed, and in which lines.
set -u
export T=$(realpath "$1") ANATHEMA_FAKE_CORE=$(realpath "$2") TEST=${5:-a_copy_on_the_usb_drive_installs_without_a_network}
mkdir "$4" || exit 2
export OUT=$(realpath "$4")
seq "$3" | taskset -c "$(($(nproc) - 1))" xargs -P8 -I{} bash -c 'timeout 300 "$T" --exact "$TEST" > "$OUT/{}.log" 2>&1; echo $? > "$OUT/{}.exit"'
echo "$3 runs, $(cat "$OUT"/*.exit | grep -vcx 0) failed"
grep -ohE "ui.rs:[0-9]+" "$OUT"/*.log | sort | uniq -c
