#!/bin/bash
# A local copy of the update feed for the companion test, served to the guest at http://10.0.2.2:8088/releases.json
# (QEMU user networking). Same JSON shape as GitHub's releases API; the release is signed with KEY exactly like a real
# one, so the app and the helper run their real checks.
#   feed.sh DIR KEY.pem VERSION NAME [stick image]    then: python3 -m http.server 8088 -d DIR
# The test release replaces anathema/xargs.txt with the stick's own plus `anathema.update=VERSION`, so after a restart
# `sysctl kern.bootargs` in the guest shows which version booted. A real release ships loader/kext/kernel files.
set -euo pipefail
D=$1; KEY=$2; V=$3; N=$4; STICK=${5:-${DEBDIR:-/mnt/MediaLibrary/m27pipe}/$4.stick.img}
H=$(cd "$(dirname "$0")" && pwd); REPO=$(cd "$H/../../../../.." && pwd)
S=$(mktemp -d); trap 'rm -rf "$S"' EXIT
mtype -i "$STICK" ::/anathema/xargs.txt | tr -d '\r\n' | sed 's/ anathema\.update=[^ ]*//' > "$S/xargs.txt"
printf ' anathema.update=%s\n' "$V" >> "$S/xargs.txt"
printf 'Test release %s: boot arguments carry anathema.update=%s.\n' "$V" "$V" > "$S/notes.txt"
mkdir -p "$D"; rm -rf "$D/$V"
"$REPO/tools/release/system-update.sh" --notes "$S/notes.txt" "$V" "$D/$V" "$KEY" "$S/xargs.txt=esp:anathema/xargs.txt:boot-args"
python3 - "$D" "$V" <<'EOF'
import json, os, sys, time
d, v = sys.argv[1:]
rels = []
for ver in sorted(os.listdir(d), key=lambda s: [int(x) for x in s.split('.')] if s[0].isdigit() else [0], reverse=True):
    p = os.path.join(d, ver)
    if not os.path.isdir(p): continue
    m = json.load(open(os.path.join(p, 'manifest.json')))
    rels.append({"tag_name": f"system-v{ver}", "name": f"Anathema {ver}", "body": m.get("notes", ""), "draft": False,
                 "prerelease": False, "published_at": time.strftime('%Y-%m-%dT%H:%M:%SZ', time.gmtime()),
                 "html_url": f"https://github.com/summythq/anathema/releases/tag/system-v{ver}",
                 "assets": [{"name": a, "size": os.path.getsize(os.path.join(p, a)),
                             "browser_download_url": f"http://10.0.2.2:8088/{ver}/{a}"} for a in sorted(os.listdir(p))]})
json.dump(rels, open(os.path.join(d, 'releases.json'), 'w'), indent=1)
print(f"feed: {len(rels)} release(s) in {d}/releases.json")
EOF
