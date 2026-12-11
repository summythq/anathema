#!/bin/bash
# usage: compat.sh file -> prints missing non-weak imports vs exports_all.txt
f="$1"
nm -m -u -arch x86_64 "$f" 2>/dev/null | grep -v weak | sed -E 's/^ *\(undefined\) (external )?//; s/ \(from .*//; s/ \(dynamically looked up\)//' | sort -u | comm -23 - exports_all.txt
