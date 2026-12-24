#!/bin/bash
# Builds m27aot's runtime objects with the real macOS SDK and pins them: tools/m27/rt-manifest.sh OUTDIR
# Writes OUTDIR/{aot_rt.c.o,aot_abi.c.o,aot_eh.c.o,aot_x86.s.o,aot_cxx.cpp.o,aot_swlayout.c.o,aot_swhook.c.o,rt.stamp,rt.manifest}. anathema-core refuses a runtime
# without that manifest (crates/anathema-core/src/rt.rs): an SDK-free or Linux build of the same sources never booted.
set -euo pipefail
# what this builds may run on another PC: never FMA3, whatever the environment says
export M27AOT_X86_FMA=0
[ "$(uname -s)" = Darwin ] || { echo "rt-manifest.sh only runs on macOS: the runtime must be built with the real SDK" >&2; exit 1; }
out=${1:?usage: rt-manifest.sh OUTDIR}
root=$(cd "$(dirname "$0")/../.." && pwd)
commit=$(git -C "$root" rev-parse HEAD)
if [ -n "$(git -C "$root" status --porcelain -- tools/m27/aot)" ]; then
	echo "tools/m27/aot has uncommitted changes: the manifest would pin a commit that does not match" >&2
	exit 1
fi
(cd "$root/tools/m27/aot" && cargo build --release --locked 2>/dev/null || cargo build --release)
rm -rf "$out"
"$root/tools/m27/aot/target/release/m27aot" --build-rt "$out"
{
	echo "format 1"
	echo "built macos-sdk"
	echo "commit $commit"
	for f in aot_rt.c.o aot_abi.c.o aot_eh.c.o aot_x86.s.o aot_cxx.cpp.o aot_swlayout.c.o aot_swhook.c.o aot_spatial.s.o rt.stamp; do
		echo "sha256 $(shasum -a 256 "$out/$f" | cut -d' ' -f1) $f"
	done
} >"$out/rt.manifest"
echo "pinned $out at $commit"
