#!/usr/bin/env python3
"""List imports of arm64e binaries whose x86_64 implementation reads a large by-value aggregate from the incoming
stack (audit_token_t, CGRect-like structs: memory class on x86_64, a pointer or v registers on arm64) and that m27aot
has no typed signature for. Such a call through the generic bridge passes garbage (launchd died in
sandbox_check_network, mds in TCCAccessCheckAuditToken). Heuristic: triage each hit by reading its prologue.

Signals on the x86_64 callee (rbp frames, incoming stack arguments at 0x10(%rbp)):
  addr   leaq 0x10(%rbp)           the address of the stack arguments is taken (struct copied or used by reference;
                                   a va_list setup looks the same: variadics are listed in variadic_db.rs/bridge.rs)
  vec    movaps/movups/movdqa/movdqu from 0x10..0x38(%rbp)   a 16-byte slice of a struct
  slots  3 or more distinct 8-byte slots read from 0x10..0x38(%rbp) (movsd/movq/movl...)
usage: find_byvalue.py X86ROOT BINARY...    X86ROOT: the extracted x86_64 cache tree (usr/lib, System/Library...)"""
import collections, concurrent.futures as cf, glob, os, re, subprocess, sys

def dyld_info(flag, path):
    for arch in ("arm64e", "arm64"):
        out = subprocess.run(["dyld_info", "-arch", arch, flag, path], capture_output=True, text=True).stdout
        if out:
            break
    return out

here = os.path.dirname(os.path.abspath(__file__))
known = set()
for f in ("variadic_db.rs", "bridge.rs", "csig_db.rs"):
    known |= set(re.findall(r'\("([A-Za-z_]\w*)"', open(os.path.join(here, "src", f)).read()))

root = sys.argv[1]
bins = []
for a in sys.argv[2:]:   # "@file": one binary per line (paths with spaces)
    bins += open(a[1:]).read().splitlines() if a.startswith("@") else [a]
wanted = collections.defaultdict(set)
users = collections.defaultdict(set)
SYSLIBS = ["/usr/lib/system/" + os.path.basename(p) for p in glob.glob(os.path.join(root, "usr/lib/system/*.dylib"))]
for b in bins:
    deps = [l.split()[-1] for l in dyld_info("-dependents", b).splitlines()
            if l.strip().startswith(("/", "load", "weak", "re-export")) and l.split()[-1].startswith("/")]
    by_name = {}
    for d in deps:
        n = os.path.basename(d)
        by_name[n.split(".")[0]] = d
        by_name[n] = d
    for sym, lib in re.findall(r"^\s*(?:0x[0-9A-F]+\s+)?_(\w+).*\(from ([^)]+)\)", dyld_info("-imports", b), re.M):
        if sym in known or sym.startswith(("OBJC_", "$s", "swift", "_Z", "ZN", "_ZN", "kCF", "k", "NS", "dispatch_")):
            continue
        users[sym].add(os.path.basename(b))
        path = by_name.get(lib)
        if lib == "libSystem":
            for s in SYSLIBS:
                wanted[s].add(sym)
        elif path:
            wanted[path].add(sym)

LABEL = re.compile(r"^(_\S+):$")
STK = re.compile(r"(?<![-\w])0x(10|18|20|28|30|38)\(%rbp\)")
def scan(path, syms):
    f = os.path.join(root, path.lstrip("/"))
    if not os.path.exists(f):
        return {}
    p = subprocess.Popen(["otool", "-tV", "-arch", "x86_64", f], stdout=subprocess.PIPE, text=True, errors="replace")
    hits, cur, sig, far = {}, None, None, 0
    def flush():
        if cur and sig and (sig["addr"] or sig["vec"] or len(sig["slots"]) >= 3):
            hits[cur] = (path, sig["addr"], sig["vec"], len(sig["slots"]))
    for line in p.stdout:
        m = LABEL.match(line.strip())
        if m:
            flush()
            n = m.group(1)[1:]
            cur = n if n in syms else None
            sig = {"addr": 0, "vec": 0, "slots": set()} if cur else None
            far = 0
            continue
        if not cur:
            continue
        parts = line.split("\t")
        try:
            addr = int(parts[0], 16)
        except ValueError:
            continue
        op = parts[1] if len(parts) > 1 else ""
        # the function ends at a return/ud2 that no branch jumps past (an unlabelled function follows it)
        if op.startswith("j"):
            t = re.search(r"0x([0-9a-f]+)", line)
            if t:
                far = max(far, int(t.group(1), 16))
        if (op.startswith(("retq", "ud2")) or op.startswith("jmp")) and addr >= far and op.startswith(("retq", "ud2")):
            flush(); cur = None; continue
        s = STK.search(line)
        if not s:
            continue
        if "\tleaq\t0x10(%rbp)" in line:
            sig["addr"] += 1
        elif re.search(r"\t(movaps|movups|movdqa|movdqu|vmovups|vmovaps)\t", line):
            sig["vec"] += 1
        elif re.search(r"\t(mov\w*|cmp\w*|add\w*)\t.*0x[0-9a-f]+\(%rbp\)", line) and not re.search(r"\(%rbp\),.*\(%rbp\)", line):
            sig["slots"].add(s.group(1))
    flush()
    p.wait()
    return hits

hits = {}
with cf.ThreadPoolExecutor(max_workers=int(os.environ.get("JOBS", "4"))) as ex:
    futs = [ex.submit(scan, p, s) for p, s in sorted(wanted.items())]
    for fu in futs:
        hits.update(fu.result())
for s in sorted(hits):
    path, a, v, n = hits[s]
    print(f"{s}\t{os.path.basename(path)}\taddr={a} vec={v} slots={n}\t{','.join(sorted(users[s]))}")
print(f"{len(hits)} hits among {sum(len(v) for v in wanted.values())} (symbol, library) candidates", file=sys.stderr)
