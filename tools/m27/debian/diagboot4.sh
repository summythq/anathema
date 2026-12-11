#!/bin/bash
# diag boot of the root as it is (fix87 installed); if the guest stops writing its log, capture where the CPU is
# usage: diagboot4.sh TAG BP...
# diagboot3 variant: the gdbstub tracer attaches 1 s after qemu starts, with the given fixed breakpoints (hex VAs, the
# last one is treated as the stop target), for faults that happen during early kernel boot
# diagboot2 plus a gdbstub tracer: 90 s in it reads the IDT base, sets hardware breakpoints on the IST1 error-code
# trampolines (#GP, #SS, #DF) and on dblmap+0xa2dc00 (the bad target seen in boot180-183), and single-steps from
# the first hit to the bad target (gdbtrace.py, log in TAG.gdb)
# like chain155.sh, plus on a stall: the TSS, the trampoline handler table, the frozen user thread's frame-pointer chain,
# the bytes around its GS base (pthread TSD) and the code at R11 (boot175 froze in a recursive page fault)
cd ~/m27
T=$1; shift; BPS="$*"; ST=diagboot2-$T.status; : > $ST
mon() { echo "$*" | socat -t3 - UNIX-CONNECT:$HOME/m27/mon.sock 2>/dev/null | tr -d '\r' | grep -v '^(qemu)\|^QEMU '; }
while pgrep -f "^qemu-system-x86_64 " >/dev/null; do sleep 5; done
rm -f diag.img; truncate -s 16M diag.img; printf M27DIAGDISK | dd of=diag.img conv=notrunc 2>/dev/null
EXTRA="-gdb tcp:127.0.0.1:1234 -drive file=diag.img,format=raw,if=none,id=dg -device ide-hd,bus=ide.2,drive=dg" ./run.sh boot $T 1860 &
(sleep 1; : > $T.gdb; timeout 1800 python3 gdbtrace.py $T.gdb $BPS >> $T.gdb 2>&1) &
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
	R=$(mon "info registers")
	reg() { echo "$R" | grep -o "$1=[0-9a-f]*" | head -1 | cut -d= -f2; }
	rbp=$(reg RBP); r11=$(reg R11)
	gsb=$(echo "$R" | awk '/^GS =/ {print $3}'); trb=$(echo "$R" | awk '/^TR =/ {print $3}'); idt=$(echo "$R" | awk '/^IDT=/ {print $2}')
	echo "=== TSS at $trb" >> $T.stall; mon "x /26wx 0x$trb" >> $T.stall
	tbl=$(printf "%x" $(( 0x$idt - 0x94000 + 0xb000 )))
	echo "=== handler table at $tbl" >> $T.stall; mon "x /8gx 0x$tbl" >> $T.stall; mon "gva2gpa 0x$tbl" >> $T.stall
	echo "=== code at R11 $r11" >> $T.stall; mon "x /8gx 0x$r11" >> $T.stall
	echo "=== GS base $gsb" >> $T.stall; mon "x /96gx $(printf 0x%x $(( 0x$gsb - 0x200 )))" >> $T.stall
	echo "=== rbp chain" >> $T.stall; b=$rbp
	for n in $(seq 1 16); do l=$(mon "x /2gx 0x$b" | tail -1); echo "$l" >> $T.stall; nb=$(echo "$l" | awk '{print $2}' | sed 's/^0x//'); [ -z "$nb" ] && break; [ "$nb" = 0000000000000000 ] && break; b=$nb; done
	echo "=== IDT 0..255 at $idt" >> $T.stall; mon "x /512gx 0x$idt" >> $T.stall
	echo "=== IDT phys" >> $T.stall; mon "gva2gpa 0x$idt" >> $T.stall
	urip=$(mon "x /1gx $(printf 0x%x $(( 0x$sp + 0x50 )))" | tail -1 | awk "{print \$2}")
	echo "=== user code at $urip" >> $T.stall; mon "x /12i $(printf 0x%x $(( urip - 16 )))" >> $T.stall; mon "x /48bx $(printf 0x%x $(( urip - 16 )))" >> $T.stall
	echo "=== stack at RSP $sp" >> $T.stall; mon "x /96gx 0x$sp" >> $T.stall
	echo "=== frame at RBP $bp" >> $T.stall; mon "x /16gx 0x$bp" >> $T.stall
fi
R2=$(mon "info registers"); idt2=$(echo "$R2" | awk '/^IDT=/ {print $2}')
[ -n "$idt2" ] && { echo "=== IDT 0..31 at end ($idt2)" >> $T.idt; mon "x /64gx 0x$idt2" >> $T.idt; }
sleep 5
mon "screendump /tmp/$T.ppm" >/dev/null; sleep 3; pnmtopng /tmp/$T.ppm > shots/${T}_end.png
./killqemu.sh; wait
tail -c +1048577 diag.img | tr -d '\000' > ${T/boot/diag}.txt
echo CHAINDONE >> $ST
