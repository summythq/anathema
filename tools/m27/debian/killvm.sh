#!/bin/bash
# kills the test VM and its helpers; patterns are anchored so they never match an ssh command line
for p in $(pgrep -f "^/bin/bash ./chain") $(pgrep -f "^timeout [0-9]+ python3") $(pgrep -f "^python3 -u (lmstep|ebx|lmcatch)") $(pgrep -f "^timeout [0-9]+ qemu") $(pgrep -f "^qemu-system-x86_64 ") $(pgrep -f "^/bin/bash ./shotloop"); do kill $p 2>/dev/null; done
