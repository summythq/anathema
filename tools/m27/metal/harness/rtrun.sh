#!/bin/sh
# rtrun.sh [SECONDS]: every rttest case in a process of its own, killed after SECONDS (a hang is a FAIL, not a stuck run)
T=${1:-60}
for n in 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20 21 22 23 24 25 26 27 28 29 30 31 32 33 34 35 36 37 38 39 40 41 42 43 44 56 57; do
	./rttest $n > /tmp/rt.$$ 2>&1 &
	p=$!
	i=0
	while kill -0 $p 2>/dev/null && [ $i -lt $T ]; do sleep 1; i=$((i + 1)); done
	if kill -0 $p 2>/dev/null; then kill -9 $p; echo "FAIL RT-1-$n hang (killed after ${T}s)"; else grep -E "^(PASS|FAIL)" /tmp/rt.$$ || echo "FAIL RT-1-$n crashed: $(tail -1 /tmp/rt.$$)"; fi
done
rm -f /tmp/rt.$$
