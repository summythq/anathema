#!/bin/sh
# Build uwtest without an SDK (Linux or macOS): clang + ld64.lld against the three minimal .tbd stubs here.
# On a Mac with the SDK: clang -fobjc-exceptions uwtest.m -framework CoreFoundation -o uwtest
cd "$(dirname "$0")" &&
clang -target x86_64-apple-macos15 -fobjc-exceptions -fexceptions -O1 -Wno-incompatible-library-redeclaration -c uwtest.m -o uwtest.o &&
ld64.lld -arch x86_64 -platform_version macos 15.0 15.0 -o uwtest uwtest.o libSystem.tbd libobjc.tbd CoreFoundation.tbd &&
rm -f uwtest.o
