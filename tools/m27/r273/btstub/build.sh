#!/bin/sh
# Builds ../pipeline/guest/anathema-btstub from btstub.c with clang and ld64.lld; no SDK, no Mac.
# build.sh --check builds it aside and compares (compiled code, so a match depends on the clang version: 23).
set -e
cd "$(dirname "$0")"
out=../pipeline/guest/anathema-btstub
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
"${CC:-clang}" -target x86_64-apple-macos15 -fblocks -Os -Wall -Werror -c btstub.c -o "$tmp/btstub.o"
"${LD64_LLD:-ld64.lld}" -arch x86_64 -platform_version macos 15.0 15.0 -adhoc_codesign -o "$tmp/anathema-btstub" "$tmp/btstub.o" libSystem.tbd
if [ "$1" = --check ]; then
	cmp "$tmp/anathema-btstub" "$out" && echo "anathema-btstub matches btstub.c"
else
	install -m 755 "$tmp/anathema-btstub" "$out"
fi
