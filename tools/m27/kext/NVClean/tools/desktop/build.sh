#!/usr/bin/env bash
# build.sh DIR METAL: the folder "card" for the stick: the Metal package (tools/metal/build.sh, whose work folder is METAL), "desktop", and one "i" for both.
# SDK: the full macOS SDK, as there. Needs clang-19 and lld-19.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd); [ $# = 2 ] || { sed -n '2,3p' "$0"; exit 2; }; : "${SDK:?}"
mkdir -p "$1"; W=$(cd "$1" && pwd); M=$(cd "$2" && pwd); export PATH=$PATH:${LLVM:-/usr/lib/llvm-19/bin}
O=$W/card/desktop; mkdir -p "$O/bin" "$W/card/metal"; cp -r "$M/stick/metal/." "$W/card/metal/"
cp "$here/../metal/install.sh" "$W/card/metal/i"; cp "$here/../metal/run.sh" "$W/card/metal/m"       # as they are now, also when the layer was built earlier
(cd "$W/card/metal" && find . -type f ! -name SHA256 | sort | xargs sha256sum > SHA256)
cp "$here/all.sh" "$W/card/i"
cp "$here/switches.sh" "$W/card/w"; cp "$here/blank.sh" "$W/card/b"; cp "$here/wmfix.sh" "$W/card/m"      # m needs card/wm, made from macOS (docs/WINDOW-DRAG.md): not from here
c() { clang -target x86_64-apple-macos15 -isysroot "$SDK" -fuse-ld=lld -Wl,-adhoc_codesign -O2 -Wall -Wextra -Werror -Wno-unused-parameter "$@"; }
c -o "$O/bin/cachefix" "$here/cachefix.c"
c -o "$O/bin/pipectl" "$here/pipectl.c" -framework IOKit -framework CoreFoundation
c -fobjc-arc -o "$O/bin/deskmove" "$here/deskmove.m" -framework AppKit -framework Foundation -framework IOKit -framework CoreFoundation -framework QuartzCore
c -fobjc-arc -o "$O/bin/shorts" "$here/shorts.m" -framework Foundation -framework Metal
cp "$M/metal/mtlwin" "$O/bin/"; cp "$here/install.sh" "$O/i"; cp "$here/guard.sh" "$O/g"; cp "$here/test.sh" "$O/t"; cp "$here/guard.plist" "$O/"
for f in "$O"/bin/*; do h=$(llvm-objdump --macho --private-headers "$f"); grep -q LC_CODE_SIGNATURE <<< "$h"; n=$(awk '$1 == "stroff" { print $2; exit }' <<< "$h"); [ $((n % 8)) = 0 ] || { echo "$f: dyld would refuse it"; exit 1; }; done
(cd "$O" && find . -type f ! -name SUMS ! -name 'desktop-*' ! -name 'guard-*.txt' | sort | xargs sha256sum > SUMS && cat SUMS)
