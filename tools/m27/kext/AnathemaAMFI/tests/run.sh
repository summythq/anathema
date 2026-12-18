#!/bin/bash
# Build and run the host test of the trust cache (trustcache.c), with the sanitizers when the compiler has them.
#   tests/run.sh [FILE [HEX | !HEX ...]]   (arguments go to trustcache_test, see its header)
set -e
here=$(cd "$(dirname "$0")" && pwd)
out=${TMPDIR:-/tmp}/anx-trustcache-test.$$
trap 'rm -f "$out"' EXIT
cc=${CC:-cc}
flags="-std=c11 -O1 -g -Wall -Wextra -Werror"
if ! $cc $flags -fsanitize=address,undefined -o "$out" "$here/trustcache_test.c" "$here/../trustcache.c" 2>/dev/null; then
	$cc $flags -o "$out" "$here/trustcache_test.c" "$here/../trustcache.c"
fi
"$out" "$@"
