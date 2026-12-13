#!/bin/bash
# Stages a built anathema-core and its assets for make-app.sh. Nothing is built here.
#   bundle-core.sh --core PATH [--core PATH2] --assets DIR [--stage DIR]
# --core can be given twice (x86_64 and arm64): the two are joined with lipo.
# The core and m27aot must contain x86_64: they run on the PC's side of the tool chain.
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

need_x86() {
  local file="$1" archs
  archs="$(lipo -archs "$file" 2>/dev/null)" || { echo "$file is not a Mach-O file" >&2; exit 1; }
  case " $archs " in *" x86_64 "*) ;; *) echo "$file has no x86_64 slice (has: $archs)" >&2; exit 1 ;; esac
}

for c in "${cores[@]}"; do [ -f "$c" ] || { echo "missing core: $c" >&2; exit 1; }; done
[ -d "$assets" ] || { echo "missing assets folder: $assets" >&2; exit 1; }
for f in BOOTX64.EFI m27aot rt/rt.manifest; do [ -e "$assets/$f" ] || { echo "assets is missing $f" >&2; exit 1; }; done
compgen -G "$assets/Anathema*.kext" > /dev/null || { echo "assets has no Anathema*.kext" >&2; exit 1; }
need_x86 "$assets/m27aot"

rm -rf "$stage"
mkdir -p "$stage"
if [ ${#cores[@]} -eq 1 ]; then
  cp "${cores[0]}" "$stage/anathema-core"
else
  lipo -create "${cores[@]}" -output "$stage/anathema-core"
fi
chmod 755 "$stage/anathema-core"
need_x86 "$stage/anathema-core"
cp -R "$assets" "$stage/assets"
# Optional version strings, for the installer's update check: PATH.version next to the core, VERSION in the assets.
[ -f "${cores[0]}.version" ] && cp "${cores[0]}.version" "$stage/core.version"
[ -f "$assets/VERSION" ] && cp "$assets/VERSION" "$stage/assets.version"

echo "staged in $stage: anathema-core ($(lipo -archs "$stage/anathema-core")), assets/"
