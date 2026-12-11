#!/usr/bin/env python3
"""compare_tar.py GUEST_TARGET_TAR HOST_TREE BASE.jsonl APPLY.jsonl

Compare the paths in the guest's target.tar (dump.sh: dslocal, Users, Library/Preferences, LaunchDaemons/Agents,
xpc.launchd, init_featureflags, kcpassword) with the host tree after root-apply. Owner and mode on the host side come
from the merged manifests (later lines win), as the APFS writer would apply them. Plists whose bytes differ are
compared by value, with random UUIDs (users' generateduid, the UUIDs dscl puts in groups' groupmembers) normalized.
Also lists paths that exist on only one side (inside the dumped subtrees).
"""
import json, os, plistlib, stat, sys, tarfile

guest_tar, tree, *mans = sys.argv[1:]
meta = {}
for m in mans:
    for line in open(m):
        line = line.strip()
        if line:
            o = json.loads(line)
            meta.setdefault(o["path"], {}).update({k: o[k] for k in ("uid", "gid", "mode", "flags") if k in o})


def host_meta(p):
    st = os.lstat(os.path.join(tree, p.lstrip("/")))
    m = meta.get(p, {})
    return m.get("uid", 0), m.get("gid", 0), m.get("mode", st.st_mode & 0o7777), st


def norm_policy(v):
    # accountPolicyData holds an XML plist with the record's creationTime: compare its keys, not the time
    out = []
    for b in v if isinstance(v, list) else [v]:
        try:
            d = plistlib.loads(b)
            out.append({k: "<time>" if k.endswith("Time") else x for k, x in d.items()})
        except Exception:
            out.append(b)
    return out


def norm(v, uuids):
    if isinstance(v, dict):
        return {k: norm_policy(x) if k == "accountPolicyData" else norm(x, uuids) for k, x in v.items()}
    if isinstance(v, list):
        return [norm(x, uuids) for x in v]
    if isinstance(v, str) and len(v) == 36 and v.count("-") == 4:
        return uuids.setdefault(v, f"UUID{len(uuids)}")
    return v


def fmt(b):
    return "binary" if b[:8] == b"bplist00" else "xml" if b.lstrip()[:5] == b"<?xml" else "other"


tf = tarfile.open(guest_tar)
seen, bad, roots = set(), 0, set()
for ti in tf:
    name = ti.name[2:] if ti.name.startswith("./") else ti.name
    name = name.rstrip("/")
    p = "/" + name
    seen.add(p)
    roots.add(p.split("/")[1] if p.count("/") >= 1 else p)
    hp = os.path.join(tree, name)
    if not os.path.lexists(hp):
        print(f"ONLY-GUEST {p} ({'dir' if ti.isdir() else 'link' if ti.issym() else 'file'})"); bad += 1; continue
    uid, gid, mode, st = host_meta(p)
    gk = "dir" if ti.isdir() else "link" if ti.issym() else "file"
    hk = "dir" if stat.S_ISDIR(st.st_mode) else "link" if stat.S_ISLNK(st.st_mode) else "file"
    diffs = []
    if gk != hk: diffs.append(f"type {gk}!={hk}")
    if (ti.uid, ti.gid) != (uid, gid): diffs.append(f"owner {ti.uid}:{ti.gid}!={uid}:{gid}")
    if gk != "link" and (ti.mode & 0o7777) != mode: diffs.append(f"mode {oct(ti.mode & 0o7777)}!={oct(mode)}")
    if gk == "link" and ti.linkname != os.readlink(hp): diffs.append(f"link {ti.linkname}!={os.readlink(hp)}")
    if gk == hk == "file":
        g = tf.extractfile(ti).read(); h = open(hp, "rb").read()
        if g != h:
            try:
                gu, hu = {}, {}
                gv, hv = norm(plistlib.loads(g), gu), norm(plistlib.loads(h), hu)
                if gv != hv:
                    keys = sorted(set(gv) | set(hv)) if isinstance(gv, dict) and isinstance(hv, dict) else []
                    kd = [k for k in keys if gv.get(k) != hv.get(k)]
                    diffs.append(f"plist values differ: keys {kd[:12]}" + (f" guest={ {k: gv.get(k) for k in kd[:4]} } host={ {k: hv.get(k) for k in kd[:4]} }" if kd else ""))
                elif list(gv) != list(hv) if isinstance(gv, dict) else False:
                    diffs.append(f"plist key order differs")
                if fmt(g) != fmt(h): diffs.append(f"format {fmt(g)}!={fmt(h)}")
                if not diffs: diffs.append(f"(plist bytes differ, values equal, both {fmt(g)})")
            except Exception:
                diffs.append(f"content differs ({len(g)} vs {len(h)} bytes)")
    if diffs:
        if not (len(diffs) == 1 and diffs[0].startswith("(")): bad += 1
        print(f"{p}: " + "; ".join(diffs))

# host paths in the dumped subtrees that the guest does not have
dumped = [t for t in ("/private/var/db/dslocal", "/Users", "/Library/Preferences", "/Library/LaunchDaemons",
                      "/System/Library/LaunchDaemons", "/System/Library/LaunchAgents") if t in seen]
for top in dumped:
    for dp, dns, fns in os.walk(os.path.join(tree, top.lstrip("/"))):
        for n in dns + fns:
            p = "/" + os.path.relpath(os.path.join(dp, n), tree)
            if p not in seen:
                print(f"ONLY-HOST {p}"); bad += 1
print(f"== {len(seen)} guest paths, {bad} real differences")
