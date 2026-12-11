#!/usr/bin/env python3
"""Ownership manifest (JSON lines, README-portable.md "Ownership manifest") from root tars, in extraction order:
the base that root-apply's --base-manifest takes. Later tars win, as when they are untarred over each other.

usage: tar_manifest.py A.tar [B.tar ...] > base.jsonl
"""
import json, sys, tarfile

seen = {}
for t in sys.argv[1:]:
    with tarfile.open(t, 'r|') as tf:
        for m in tf:
            p = m.name[2:] if m.name.startswith('./') else m.name
            p = '/' + p.strip('/')
            if p == '/':
                continue
            seen[p] = (m.uid, m.gid, m.mode & 0o7777)
out = sys.stdout
for p in sorted(seen):
    u, g, mode = seen[p]
    out.write(json.dumps({'path': p, 'uid': u, 'gid': g, 'mode': mode, 'flags': 0}, separators=(',', ':')) + '\n')
