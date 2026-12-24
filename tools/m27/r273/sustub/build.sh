#!/bin/sh
# Builds ../pipeline/guest/anathema-sustub from sustub.m with clang and ld64.lld; no SDK, no Mac.
# build.sh --check builds it aside and compares (compiled code, so a match depends on the clang version: 23).
set -e
cd "$(dirname "$0")"
out=../pipeline/guest/anathema-sustub
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
"${CC:-clang}" -target x86_64-apple-macos15 -fblocks -fno-objc-arc -Os -Wall -Werror -c sustub.m -o "$tmp/sustub.o"
"${LD64_LLD:-ld64.lld}" -arch x86_64 -platform_version macos 15.0 15.0 -adhoc_codesign -o "$tmp/anathema-sustub" "$tmp/sustub.o" *.tbd
if [ "$1" = --check ]; then
	cmp "$tmp/anathema-sustub" "$out" && echo "anathema-sustub matches sustub.m"
else
	install -m 755 "$tmp/anathema-sustub" "$out"
fi
