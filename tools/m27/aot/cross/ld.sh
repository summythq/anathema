#!/bin/bash
# Linker for Rust's x86_64-apple-darwin target on Linux (cargo's linker; rustc speaks ld64 to it): ld64.lld, with
# libSystem from stubs/libSystem.tbd, a stub written by build-darwin.sh from what the objects import. No SDK.
# CROSS_UNDEF=1 links with `-undefined dynamic_lookup` (the first pass, to learn the imports).
D=$(cd "$(dirname "$0")" && pwd)
args=()
for a in "$@"; do case $a in -fuse-ld=*|-nodefaultlibs|-m64) ;; *) args+=("$a") ;; esac; done
[ -n "${CROSS_UNDEF:-}" ] && args+=(-undefined dynamic_lookup)
exec ld64.lld -L"$D/stubs" "${args[@]}"
