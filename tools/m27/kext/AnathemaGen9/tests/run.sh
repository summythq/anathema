#!/bin/bash
# host tests of the portable core on the simulated chip, side by side; OUT = where the program goes
set -e
cd "$(dirname "$0")"; B=${OUT:-$(mktemp -d)}
${CXX:-c++} -std=gnu++17 -g -O2 -Wall -Wextra -fsanitize=address,undefined g9_test.cpp ../g9.cpp -o "$B/g9_test"
[ $# -gt 0 ] || set -- $("$B/g9_test" list)
printf '%s\n' "$@" | xargs -P 4 -I{} sh -c 's=$(date +%s); "$1/g9_test" "$2" > "$1/$2.log" 2>&1; r=$?; sort "$1/$2.log" | uniq -c | sort -rn | head -12; echo "       $(($(date +%s) - s)) s"; exit $r' _ "$B" {}
