#!/bin/bash
# Layout/constant check of rt/sdkfree (macOS only; needs the SDK). check.c and check_cxx.cpp are compiled
# against the SDK (this proves the expected numbers) and against rt/sdkfree (this proves the headers).
# check_cxx.cpp also needs LLVM libc++ headers for the sdkfree run: M27AOT_LIBCXX_INC (rt/sdkfree/fetch-libcxx.sh).
set -e
D=$(cd "$(dirname "$0")" && pwd)
RI=$(clang -print-resource-dir)/include
T=(-target x86_64-apple-macos14.0 -fsyntax-only)
clang "${T[@]}" "$D/check.c" && echo "check.c: SDK ok"
clang "${T[@]}" -nostdinc -isystem "$RI" -isystem "$D" "$D/check.c" && echo "check.c: sdkfree ok"
clang++ "${T[@]}" -std=c++17 "$D/check_cxx.cpp" && echo "check_cxx.cpp: SDK ok"
if [ -n "$M27AOT_LIBCXX_INC" ]; then
	clang++ "${T[@]}" -std=c++17 -nostdinc -nostdinc++ -isystem "$M27AOT_LIBCXX_INC" -isystem "$RI" -isystem "$D" "$D/check_cxx.cpp" && echo "check_cxx.cpp: sdkfree ok"
fi
