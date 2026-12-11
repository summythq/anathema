#!/bin/bash
# diag boot of the root as it is (fix87 installed); if the guest stops writing its log, capture where the CPU is
# usage: diagboot.sh TAG   (run from ~/m27 on the test box)
cd ~/m27
T=$1; ST=diagboot-$T.status; : > $ST
mon() { echo "$*" | socat -t3 - UNIX-CONNECT:$HOME/m27/mon.sock 2>/dev/null | tr -d '\r' | grep -v '^(qemu)\|^QEMU '; }
while pgrep -f "^qemu-system-x86_64 " >/dev/null; do sleep 5; done
rm -f diag.img; truncate -s 16M diag.img; printf M27DIAGDISK | dd of=diag.img conv=notrunc 2>/dev/null
EXTRA="-drive file=diag.img,format=raw,if=none,id=dg -device ide-hd,bus=ide.2,drive=dg" ./run.sh boot $T 1860 &
(sleep 3; ./shotloop.sh $T 10) &
result=timeout
for i in $(seq 1 90); do
	sleep 20
	if tail -c +1048577 diag.img | grep -aq "^m27diag: end"; then result=end; break; fi
	if tail -c +1048577 diag.img | head -c 4096 | grep -aq "^m27diag: up"; then
		now=$(date +%s); age=$((now - $(stat -c %Y diag.img))); sage=$((now - $(stat -c %Y $T.log)))
		if [ $age -gt 100 ] && [ $sage -gt 100 ]; then result=stall; break; fi
	fi
done
echo "result $result $(date +%T)" >> $ST
if [ $result = stall ]; then
	: > $T.stall
	for n in 1 2 3 4; do echo "=== sample $n $(date +%T)" >> $T.stall; mon "info status" >> $T.stall; mon "info registers" >> $T.stall; sleep 5; done
	sp=$(mon "info registers" | grep -o 'RSP=[0-9a-f]*' | head -1 | cut -d= -f2)
	bp=$(mon "info registers" | grep -o 'RBP=[0-9a-f]*' | head -1 | cut -d= -f2)
	echo "=== stack at RSP $sp" >> $T.stall; mon "x /96gx 0x$sp" >> $T.stall
	echo "=== frame at RBP $bp" >> $T.stall; mon "x /16gx 0x$bp" >> $T.stall
fi
sleep 5
mon "screendump /tmp/$T.ppm" >/dev/null; sleep 3; pnmtopng /tmp/$T.ppm > shots/${T}_end.png
./killqemu.sh; wait
tail -c +1048577 diag.img | tr -d '\000' > ${T/boot/diag}.txt
echo CHAINDONE >> $ST
