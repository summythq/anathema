#!/bin/bash
# arm64-programs.sh OUTDIR: anathema-driver, anathema-update-helper and anathema-flash for the companion app (arm64 macOS), built on Linux
# without a Mac or an SDK: rustc, ld64.lld, llvm-nm, and m27aot (M27AOT, a host build) to sign. Rust target aarch64-apple-darwin.
# The stub libraries hold exactly the names the programs import, sorted by library in lib_of; a name nobody placed stops the build.
set -euo pipefail
X=$(cd "$(dirname "$0")" && pwd); ROOT=$(cd "$X/../../../.." && pwd)
OUT=${1:?usage: arm64-programs.sh OUTDIR}; : "${M27AOT:?set M27AOT to a host build of m27aot}"
: "${CARGO_TARGET_DIR:=$ROOT/target}"; export CARGO_TARGET_DIR
S=$CARGO_TARGET_DIR/arm64-stubs; T=aarch64-apple-darwin; B=$CARGO_TARGET_DIR/$T/release
mkdir -p "$S" "$OUT"
export RUSTFLAGS="--remap-path-prefix=$ROOT=/anathema --remap-path-prefix=${CARGO_HOME:-$HOME/.cargo}=/cargo --remap-path-prefix=${RUSTUP_HOME:-$HOME/.rustup}=/rustup --remap-path-prefix=$HOME=/build"
export CARGO_TARGET_AARCH64_APPLE_DARWIN_LINKER=$X/arm64/ld.sh ANATHEMA_STUBS=$S
CF=/System/Library/Frameworks/CoreFoundation.framework/Versions/A/CoreFoundation
IOK=/System/Library/Frameworks/IOKit.framework/Versions/A/IOKit
SEC=/System/Library/Frameworks/Security.framework/Versions/A/Security
SC=/System/Library/Frameworks/SystemConfiguration.framework/Versions/A/SystemConfiguration
lib_of() {
	case $1 in
	_CF* | _kCF* | ___CF*) echo $CF ;;
	_IO[A-Z]* | _kIO*) echo $IOK ;;
	_Sec[A-Z]* | _kSec* | _SSL* | _Authorization*) echo $SEC ;;
	_SC[A-Z]* | _kSC*) echo $SC ;;
	_compression_*) echo /usr/lib/libcompression.dylib ;;
	_iconv*) echo /usr/lib/libiconv.2.dylib ;;
	_objc_* | _OBJC_* | __OBJC_*) return 1 ;; # none yet: they'd want libobjc
	*) echo /usr/lib/libSystem.B.dylib ;;
	esac
}
stub() { # file install-name version; names on stdin
	{ echo "--- !tapi-tbd"; echo "tbd-version: 4"; echo "targets: [ arm64-macos ]"; echo "install-name: '$2'"; echo "current-version: $3"
	  echo "exports:"; echo "  - targets: [ arm64-macos ]"; echo "    symbols: [ $(paste -sd, | sed 's/,/, /g') ]"; echo "..."; } >"$S/$1.tbd"
}
write_stubs() { # file with all names
	local n l
	: >"$S/placed"
	while read -r n; do l=$(lib_of "$n") || { echo "arm64-programs.sh: in which library is $n? (lib_of)" >&2; exit 1; }; echo "$l $n" >>"$S/placed"; done <"$1"
	of() { awk -v l="$1" '$1 == l {print $2}' "$S/placed"; }
	mkdir -p "$S/CoreFoundation.framework" "$S/IOKit.framework" "$S/Security.framework" "$S/SystemConfiguration.framework"
	of $CF | stub CoreFoundation.framework/CoreFoundation $CF 4000
	of $IOK | stub IOKit.framework/IOKit $IOK 275
	of $SEC | stub Security.framework/Security $SEC 60000
	of $SC | stub SystemConfiguration.framework/SystemConfiguration $SC 1
	of /usr/lib/libcompression.dylib | stub libcompression /usr/lib/libcompression.dylib 1
	of /usr/lib/libiconv.2.dylib | stub libiconv /usr/lib/libiconv.2.dylib 7
	{ echo _exit; echo dyld_stub_binder; of /usr/lib/libSystem.B.dylib; } | sort -u | stub libSystem /usr/lib/libSystem.B.dylib 1351
	for l in c m resolv pthread; do ln -sf libSystem.tbd "$S/lib$l.tbd"; done
}
build() { (cd "$ROOT" && cargo build --locked --release -p anathema-update -p anathema-driver -p anathema-flash --target $T); }
# first link with dynamic lookup, to learn the imports; then with two-level names. Cargo doesn't see the stubs, so the sources get a new time.
again() { touch "$ROOT/crates/anathema-update/src/lib.rs"; }
printf '' >"$S/none"; write_stubs "$S/none"
again; ANATHEMA_LOOKUP=1 build
for p in anathema-driver anathema-update-helper anathema-flash; do llvm-nm -u "$B/$p" | awk '{print $NF}'; done | sort -u >"$S/names"
write_stubs "$S/names"
again; build
for p in anathema-driver anathema-update-helper anathema-flash; do
	cp "$B/$p" "$OUT/$p.new"
	"$M27AOT" --sign "$OUT/$p.new" --ident "$p"
	mv -f "$OUT/$p.new" "$OUT/$p"
done
