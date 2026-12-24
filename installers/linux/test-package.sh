#!/usr/bin/env bash
# Runs package.sh with a stand-in helper (the real one is a separate build) and checks the folder and the tarball:
# the app and the helper side by side, the policy pointing at the helper, the licences, and no core, bundle or pin.
set -euo pipefail
here=$(cd -- "$(dirname -- "$0")" && pwd)
tmp=$(mktemp -d)
trap 'rm -rf -- "$tmp"' EXIT
printf '#!/bin/sh\necho stand-in helper\n' > "$tmp/anathema-flash"
chmod +x "$tmp/anathema-flash"
export CARGO_TARGET_DIR=${CARGO_TARGET_DIR:-$here/target}
out=$("$here/package.sh" --flash "$tmp/anathema-flash" --debug)
for f in anathema-installer anathema-flash LICENSES/LICENSE LICENSES/THIRD_PARTY.txt LICENSES/THIRD_PARTY_CRATES.txt dist/net.summyt.anathema.installer.policy dist/net.summyt.anathema.installer.desktop; do
    [[ -e $out/$f ]] || { echo "the package lacks $f" >&2; exit 1; }
done
[[ -x $out/anathema-flash && -x $out/anathema-installer ]] || { echo "the programs are not executable" >&2; exit 1; }
grep -q 'libexec/anathema/anathema-flash' "$out/dist/net.summyt.anathema.installer.policy" || { echo "the policy does not name the helper" >&2; exit 1; }
for gone in anathema-core assets BUILD-INFO.txt; do
    [[ ! -e $out/$gone ]] || { echo "the package still has $gone" >&2; exit 1; }
done
tarball=$(dirname "$out")/Anathema-linux-$(sed -n 's/^version = "\(.*\)"/\1/p' "$here/Cargo.toml" | head -n 1).tar.gz
listing=$(tar -tzf "$tarball")
grep -q '/anathema-flash$' <<< "$listing" || { echo "the tarball lacks the helper" >&2; exit 1; }
# and the licence check does fail on a bare tarball
mkdir "$tmp/bare" && echo x > "$tmp/bare/x"
tar -czf "$tmp/bare.tar.gz" -C "$tmp" bare
if "$here/../check-licenses.sh" "$tmp/bare.tar.gz" 2>/dev/null; then echo "check-licenses passed a bare tarball" >&2; exit 1; fi
echo "test-package: ok"
