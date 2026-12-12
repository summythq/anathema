#!/usr/bin/env python3
"""List imports of arm64e binaries that look variadic in their library's prologue (they take the address of the
incoming stack arguments, x29+0x10, and store it as a va_list) but that m27aot does not know are variadic. Such a
call passes garbage on x86_64 (logind segfaulted in DBLoggingLogWithFormat). Run on a macOS 27 Mac: it reads the
libraries from the system's shared cache. A heuristic: check each hit's prologue before adding it.

usage: find_variadics.py BINARY..."""
import collections, glob, os, re, subprocess, sys

def dyld_info(flag, path):
    for arch in ("arm64e", "arm64"):  # a few executables have no arm64e slice (Automator Application Stub)
        out = subprocess.run(["dyld_info", "-arch", arch, flag, path], capture_output=True, text=True).stdout
        if out:
            break
    return out

here = os.path.dirname(os.path.abspath(__file__))
known = set()
for f in ("variadic_db.rs", "bridge.rs"):
    known |= set(re.findall(r'\("([A-Za-z_]\w*)"', open(os.path.join(here, "src", f)).read()))

wanted = collections.defaultdict(set)   # library install path -> {symbol: users}
users = collections.defaultdict(set)
for b in sys.argv[1:]:
    deps = [l.split()[-1] for l in dyld_info("-dependents", b).splitlines() if l.strip().startswith(("/", "load", "weak", "re-export"))
            and l.split()[-1].startswith("/")]
    by_name = {}
    for d in deps:
        n = os.path.basename(d)
        by_name[n.split(".")[0]] = d
        by_name[n] = d
    for sym, lib in re.findall(r"^\s*(?:0x[0-9A-F]+\s+)?_(\w+).*\(from ([^)]+)\)", dyld_info("-imports", b), re.M):
        if sym in known or sym.startswith(("OBJC_", "$s", "swift", "_Z", "ZN", "_ZN", "kCF", "k")):
            continue
        users[sym].add(os.path.basename(b))
        path = by_name.get(lib)
        if lib == "libSystem":
            wanted["libSystem"].add(sym)
        elif path:
            wanted[path].add(sym)

LABEL = re.compile(r"^(\S+):$")
def scan(path, syms):
    hits, cur, regs, far, signed = {}, None, set(), 0, False
    for line in dyld_info("-disassemble", path).splitlines():
        m = LABEL.match(line)
        if m:
            cur = m.group(1)[1:] if m.group(1)[1:] in syms else None
            regs, far, signed = set(), 0, False
            continue
        if not cur:
            continue
        code = line.split(";")[0]
        if re.search(r"\s(b|b\.\w+|cbn?z|tbn?z)\s", code):
            far = max(far, int((re.findall(r"0x[0-9a-fA-F]+", code.split(None, 1)[1]) or ["0"])[-1], 16))
        # The function ends at a return no branch jumps past, or at a second prologue: what follows has no label
        # (TSUClamp is not variadic). The va_list can be set up far into the function (CFLogTest: 90 instructions).
        returns = re.search(r"\sret(ab|aa)?\b", code) and int(code.split()[0], 16) >= far
        prologue = re.search(r"\spacibsp\b", code)
        if returns or (prologue and signed):
            cur = None
            continue
        signed = signed or bool(prologue)
        a = re.search(r"\badd\s+(x\d+), x29, #0x10\b", line)
        if a:
            regs.add(a.group(1))
        s = re.search(r"\bstr\s+(x\d+), \[(?:sp|x29)", line)
        if s and s.group(1) in regs:
            hits[cur] = path
            cur = None
    return hits

hits = {}
for path, syms in sorted(wanted.items()):
    if path == "libSystem":
        for sub in ["/usr/lib/system/" + n for n in ("libsystem_c.dylib", "libsystem_kernel.dylib", "libsystem_trace.dylib",
                                                     "libsystem_asl.dylib", "libsystem_info.dylib", "libxpc.dylib",
                                                     "libsystem_platform.dylib", "libdispatch.dylib")]:
            hits.update(scan(sub, syms))
    else:
        hits.update(scan(path, syms))
for s in sorted(hits):
    print(f"{s}\t{hits[s]}\t{','.join(sorted(users[s]))}")
print(f"{len(hits)} unknown variadic-looking imports", file=sys.stderr)
