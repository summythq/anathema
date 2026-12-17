#!/bin/bash
# Stages a built anathema-core and its assets for make-app.sh. Nothing is built here.
#   bundle-core.sh --core PATH [--core PATH2] --assets DIR [--stage DIR]
# --core can be given twice (x86_64 and arm64): the two are joined with lipo.
# The core and m27aot run on this Mac (m27aot only emits x86_64), so either arch will do, but m27aot has to
# cover every arch the core has.
set -euo pipefail
cd "$(dirname "$0")"

cores=()
assets=""
stage="stage"
while [ $# -gt 0 ]; do
  case "$1" in
    --core) cores+=("$2"); shift 2 ;;
    --assets) assets="$2"; shift 2 ;;
    --stage) stage="$2"; shift 2 ;;
    *) echo "unknown argument: $1" >&2; exit 2 ;;
  esac
done
[ ${#cores[@]} -ge 1 ] && [ -n "$assets" ] || { echo "usage: bundle-core.sh --core PATH [--core PATH2] --assets DIR [--stage DIR]" >&2; exit 2; }

archs_of() {
  lipo -archs "$1" 2>/dev/null || { echo "$1 is not a Mach-O file" >&2; return 1; }
}

for c in "${cores[@]}"; do [ -f "$c" ] || { echo "missing core: $c" >&2; exit 1; }; done
[ -d "$assets" ] || { echo "missing assets folder: $assets" >&2; exit 1; }
for f in BOOTX64.EFI m27aot rt/rt.manifest; do [ -e "$assets/$f" ] || { echo "assets is missing $f" >&2; exit 1; }; done
# `build` refuses to start without these three.
for k in AnathemaAccel AnathemaACPIPlatform AnathemaAMFI; do
  [ -e "$assets/$k.kext/Contents/Info.plist" ] || { echo "assets is missing $k.kext" >&2; exit 1; }
done
aot_archs="$(archs_of "$assets/m27aot")"
# the core translates with m27aot's Cranelift backend (clang glue, default vector mode), so the m27aot
# must be a `cargo build --release --features cranelift` build; the core checks it too (m27aot --backends), but only
# on the user's machine. (Not run here: written on Linux, untested on a Mac.)
backends=$("$assets/m27aot" --backends 2>/dev/null || arch -x86_64 "$assets/m27aot" --backends 2>/dev/null || true)
grep -qx cranelift <<< "$backends" || { echo "$assets/m27aot has no cranelift backend (cargo build --release --features cranelift in tools/m27/aot)" >&2; exit 1; }

rm -rf "$stage"
mkdir -p "$stage"
if [ ${#cores[@]} -eq 1 ]; then
  cp "${cores[0]}" "$stage/anathema-core"
else
  lipo -create "${cores[@]}" -output "$stage/anathema-core"
fi
chmod 755 "$stage/anathema-core"
core_archs="$(archs_of "$stage/anathema-core")"
for a in $core_archs; do
  case " $aot_archs " in *" $a "*) ;; *) echo "m27aot has no $a slice (has: $aot_archs), but the core does" >&2; exit 1 ;; esac
done
cp -R "$assets" "$stage/assets"
# Optional version strings, for the installer's update check: PATH.version next to the core, VERSION in the assets.
[ -f "${cores[0]}.version" ] && cp "${cores[0]}.version" "$stage/core.version"
[ -f "$assets/VERSION" ] && cp "$assets/VERSION" "$stage/assets.version"

echo "staged in $stage: anathema-core ($(lipo -archs "$stage/anathema-core")), assets/"
