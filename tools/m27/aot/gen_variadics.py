#!/usr/bin/env python3
"""Scan the macOS SDK headers for variadic C functions and Objective-C methods and write
src/variadic_db.rs. Each entry records how many fixed arguments come first (in arm64
registers: C args from x0, ObjC args from x2 after self/_cmd) and, for printf-style
ones, which argument is the format (so the bridge can type the variadic part).

usage: gen_variadics.py [SDK]"""
import os, re, subprocess, sys

sdk = sys.argv[1] if len(sys.argv) > 1 else subprocess.check_output(["xcrun", "--show-sdk-path"], text=True).strip()
roots = [os.path.join(sdk, "System/Library/Frameworks"), os.path.join(sdk, "usr/include")]

FMT_ATTR = re.compile(r"(?:NS_FORMAT_FUNCTION|CF_FORMAT_FUNCTION|__printflike|NS_FORMAT_ARGUMENT|__printf0like|XPC_PRINTF|OS_FORMAT_PRINTF|__OS_PRINTFLIKE)\s*\(\s*(\d+)\s*,\s*(\d+)\s*\)")
GNU_FMT = re.compile(r"format\s*\(\s*(?:__)?(?:printf|__NSString__|NSString|__CFString__|CFString|os_log|os_trace)(?:__)?\s*,\s*(\d+)\s*,\s*(\d+)\s*\)")
COMMENT = re.compile(r"/\*.*?\*/|//[^\n]*", re.S)

c_funcs = {}
objc = {}

def fmt_of(text):
    m = FMT_ATTR.search(text) or GNU_FMT.search(text)
    if m:
        objc = bool(re.search(r"NS_FORMAT|CF_FORMAT|NSString|CFString", m.group(0)))
        return int(m.group(1)), int(m.group(2)), objc
    return None

for root in roots:
    for dp, dn, fn in os.walk(root):
        # kernel-side headers (kprintf, panic, a variadic `log`) say nothing about user-space symbols
        dn[:] = [d for d in dn if d not in ("Kernel.framework", "DriverKit.framework")]
        for f in fn:
            if not f.endswith(".h"):
                continue
            try:
                src = open(os.path.join(dp, f), errors="replace").read()
            except OSError:
                continue
            if "..." not in src:
                continue
            src = COMMENT.sub(" ", src)
            # statements split on ; and { }
            for stmt in re.split(r"[;{}]", src):
                if "..." not in stmt:
                    continue
                # drop preprocessor lines before joining (joined, one would swallow the declaration)
                s = " ".join(" ".join(l for l in stmt.split("\n") if not l.lstrip().startswith("#")).split())
                ms = re.search(r"(?:^|\s)([-+])\s*\(", s)
                if ms and re.search(r"\w+\s*:", s):
                    decl = s[ms.start(1):]
                    # selector: keywords before each ':'
                    body = re.sub(r"\([^()]*(?:\([^()]*\)[^()]*)*\)", " ", decl[1:])
                    kws = re.findall(r"([A-Za-z_]\w*)\s*:", body)
                    if not kws:
                        continue
                    sel = "".join(k + ":" for k in kws)
                    nfixed = len(kws)
                    fm = fmt_of(decl)
                    fmtarg = fm[0] if fm else 0
                    if not fm:
                        # a parameter named format/fmt
                        names = re.findall(r":\s*\([^)]*\)\s*(\w+)", decl)
                        for k, n in enumerate(names):
                            if "format" in n.lower() or n.lower() == "fmt":
                                fmtarg = k + 1
                    objc[sel] = (nfixed, fmtarg, 2 if fmtarg else 0)
                    continue
                # C prototype: name ( params , ... )
                mc = None
                for mm in re.finditer(r"([A-Za-z_]\w*)\s*\(([^()]*(?:\([^()]*\)[^()]*)*\.\.\.\s*)\)", s):
                    mc = mm
                    break
                if not mc:
                    continue
                name, params = mc.group(1), mc.group(2)
                if not params.rstrip().endswith("..."):
                    continue
                if name in ("if", "while", "for", "switch", "sizeof", "return", "__attribute__", "defined"):
                    continue
                if re.search(r"\(\s*\^", s):  # block typedefs
                    pass
                if "typedef" in s.split(name)[0]:
                    continue
                parts = [p for p in params.split(",")]
                nfixed = len(parts) - 1
                fm = fmt_of(s)
                fmtarg = fm[0] if fm else 0
                kind = (2 if fm[2] else 1) if fm else 0
                c_funcs.setdefault(name, (nfixed, fmtarg, kind))

# Not annotated in the headers.
for k, v in {"__sprintf_chk": (4, 4), "__snprintf_chk": (5, 5), "syslog": (2, 2), "err": (2, 2), "errx": (2, 2),
             "warn": (1, 1), "warnx": (1, 1), "errc": (3, 3), "warnc": (2, 2), "open": (2, 0), "openat": (3, 0),
             "ioctl": (2, 0), "fcntl": (2, 0), "printf": (1, 1), "fprintf": (2, 2), "sprintf": (2, 2),
             "snprintf": (3, 3), "dprintf": (2, 2), "asprintf": (2, 2), "scanf": (1, 0), "sscanf": (2, 0),
             "fscanf": (2, 0), "NSLog": (1, 1)}.items():
    if k == "NSLog":
        c_funcs[k] = (1, 1, 2)
        continue
    c_funcs[k] = (v[0], v[1], 1 if v[1] else 0)
# SystemConfiguration SPI (SCPrivate.h, not in the SDK), CFString formats
for k in ("SCPrint", "SCLog"):
    c_funcs[k] = (3, 3, 2)
# Private variadics with no SDK header, signatures read from the arm64e prologues (see find_variadics.py):
# DBLoggingLogWithFormat(flags, CFStringRef format, ...) in loginsupport; logind segfaulted without it.
c_funcs["DBLoggingLogWithFormat"] = (2, 2, 2)
# CoreUtils (rapportd); kind 3: a CoreUtils format string (%a is a network address, %H takes three arguments)
for k, n in {"ASPrintF": 2, "FatalErrorF": 1, "LogPrintF": 4, "NSAppendPrintF": 2, "NSPrintF": 1}.items():
    c_funcs[k] = (n, n, 3)
out = os.path.join(os.path.dirname(os.path.abspath(__file__)), "src", "variadic_db.rs")
with open(out, "w") as o:
    o.write("// Generated by gen_variadics.py from the macOS SDK headers. Do not edit.\n")
    o.write("// (name, fixed args, 1-based format arg or 0, format kind: 1 C string, 2 NSString/CFString, 3 CoreUtils)\n")
    o.write("pub const C_VARIADIC: &[(&str, u8, u8, u8)] = &[\n")
    for k in sorted(c_funcs):
        n, f, kd = c_funcs[k]
        o.write(f'    ("{k}", {n}, {f}, {kd}),\n')
    o.write("];\n")
    o.write("// (selector, fixed args after self/_cmd, 1-based format arg or 0, format kind)\n")
    o.write("pub const OBJC_VARIADIC: &[(&str, u8, u8, u8)] = &[\n")
    for k in sorted(objc):
        n, f, kd = objc[k]
        o.write(f'    ("{k}", {n}, {f}, {kd}),\n')
    o.write("];\n")
print(f"{len(c_funcs)} C functions, {len(objc)} ObjC selectors -> {out}")
