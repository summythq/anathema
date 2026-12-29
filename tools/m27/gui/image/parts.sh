#!/bin/bash
# The parts of the core bundle that used to come from a Mac, built on Linux from this tree:
#   parts.sh build OUTDIR      rt/ (m27aot's runtime, pinned), BOOTX64.EFI, anathema-driver, anathema-update-helper, anathema-flash, each with a
#                              PART.sources: the sha256 of every file cargo read for it
#   parts.sh check DIR         stop unless the parts in DIR were made from the files as they are in this tree
#   parts.sh app APP DIR       put DIR's programs into the companion app APP (in place) and make its signature anew
# The app itself needs Xcode: there is no way to build it here. Needs clang, ld64.lld, llvm-nm, the Rust target aarch64-apple-darwin,
# M27AOT_LIBCXX_INC (tools/m27/aot/rt/sdkfree/fetch-libcxx.sh). JOBS=6 programs at once.
set -euo pipefail
root=$(cd "$(dirname "$0")/../../../.." && pwd)
die() { echo "parts.sh: $*" >&2; exit 1; }
sub=${1:-}; [ $# -ge 2 ] || die "usage: parts.sh build OUTDIR | check DIR | app APP DIR"
export CARGO_BUILD_JOBS=${JOBS:-6} CARGO_TARGET_DIR=${CARGO_TARGET_DIR:-$root/target}
PARTS="BOOTX64.EFI anathema-driver anathema-update-helper anathema-flash"

# cargo's PROGRAM.d names every file of ours that went into PROGRAM, those read by include_bytes! too
sources() { # PROGRAM.d OUT
	{ sed 's/^[^:]*: *//' "$1" | tr ' ' '\n' | sed "s#^$root/##" | grep -v '^$'; printf '%s\n' Cargo.lock Cargo.toml rust-toolchain.toml; } | LC_ALL=C sort -u >"$2.list"
	! grep -n '^/' "$2.list" || die "$1 names files outside the tree"
	(cd "$root" && xargs -d '\n' sha256sum <"$2.list") >"$2"; rm -f "$2.list"
}
check() { # DIR
	local p bad=0
	for p in $PARTS; do
		[ -s "$1/$p" ] && [ -s "$1/$p.sources" ] || { echo "parts.sh: $1/$p: the part or its list of sources is missing" >&2; bad=1; continue; }
		(cd "$root" && sha256sum --quiet -c "$1/$p.sources" 2>&1) | head -5 | sed "s#^#parts.sh: $p was made from other sources: #" >&2 || { echo "parts.sh: $p does not fit this tree" >&2; bad=1; }
	done
	# the runtime: m27aot compares it with its own sources (rt.stamp) and looks at the objects
	local tool=$CARGO_TARGET_DIR/release/m27aot
	[ -x "$tool" ] || die "$tool is missing: parts.sh build first"
	"$tool" --check-rt-release "$1/rt" >&2 || bad=1
	[ $bad = 0 ] || die "stopped: build the parts again from this tree (parts.sh build)"
}
case $sub in
build)
	out=$2; case $out in /*) ;; *) out=$PWD/$out ;; esac
	[ ! -e "$out" ] || die "$out exists: name a new folder"
	[ -z "$(git -C "$root" status --porcelain --untracked-files=no)" ] || die "the tree has uncommitted changes"
	mkdir -p "$out"
	bash "$root/tools/m27/rt-manifest.sh" "$out/rt"
	export M27AOT=$CARGO_TARGET_DIR/release/m27aot
	bash "$root/tools/m27/aot/cross/arm64-programs.sh" "$out"
	for p in anathema-driver anathema-update-helper anathema-flash; do sources "$CARGO_TARGET_DIR/aarch64-apple-darwin/release/$p.d" "$out/$p.sources"; done
	(cd "$root" && RUSTFLAGS="--remap-path-prefix=$root=/anathema --remap-path-prefix=${CARGO_HOME:-$HOME/.cargo}=/cargo --remap-path-prefix=${RUSTUP_HOME:-$HOME/.rustup}=/rustup --remap-path-prefix=$HOME=/build" \
		cargo build --locked --release -p anathema-xboot --target x86_64-unknown-uefi)
	cp "$CARGO_TARGET_DIR/x86_64-unknown-uefi/release/anathema-xboot.efi" "$out/BOOTX64.EFI"
	sources "$CARGO_TARGET_DIR/x86_64-unknown-uefi/release/anathema-xboot.d" "$out/BOOTX64.EFI.sources"
	for p in $PARTS; do ! LC_ALL=C grep -aqF -e "$HOME" "$out/$p" || die "$p has a path of this PC in it"; done
	check "$out"; echo "PARTS-OK $out" ;;
check) check "$2"; echo "parts fit this tree" ;;
app)
	app=$2; dir=${3:?usage: parts.sh app APP DIR}; check "$dir"
	[ -f "$app/Contents/MacOS/$(basename "$app" .app)" ] || die "$app is no app"
	main=$app/Contents/MacOS/$(basename "$app" .app); tool=$CARGO_TARGET_DIR/release/m27aot
	id=$("$tool" --dump-ident "$main"); "$tool" --dump-ents "$main" >"$dir/app.ents"
	for p in anathema-driver anathema-update-helper anathema-flash; do cp "$dir/$p" "$app/Contents/MacOS/$p"; chmod 755 "$app/Contents/MacOS/$p"; done
	if [ -s "$dir/app.ents" ]; then "$tool" --sign "$main" --ident "$id" --entitlements "$dir/app.ents"; else "$tool" --sign "$main" --ident "$id"; fi
	(cd "$root" && cargo run --locked --release -q -p anathema-translate --example seal_app -- "$app")
	python3 -I "$root/tools/m27/gui/image/check-seal.py" "$app" ;;
*) die "usage: parts.sh build OUTDIR | check DIR | app APP DIR" ;;
esac
