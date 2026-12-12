# Sourced by 20/30/50-*-portable.sh after config.sh: the 27.3 tree from 05-src-portable.sh, and (with need_sign)
# the codesign/lipo stand-ins of portable/bin, which sign through m27aot.
: "${SRC_ROOT:=$WORK/root27}"
[ -f "$SRC_ROOT/.done" ] || die "SRC_ROOT=$SRC_ROOT is not an extracted 27.3 tree (run 05-src-portable.sh)"
export SRC_ROOT
need_sign() {
	if [ -z "${M27AOT:-}" ]; then
		M27AOT=$WORK/aot-target/release/m27aot
		[ -x "$M27AOT" ] || { log "building m27aot ($AOT_DIR)"; ( cd "$AOT_DIR" && CARGO_TARGET_DIR=$WORK/aot-target cargo build --release -q ); }
	fi
	[ -x "$M27AOT" ] || die "no m27aot at $M27AOT"
	export M27AOT PATH="$P/portable/bin:$PATH"
}
