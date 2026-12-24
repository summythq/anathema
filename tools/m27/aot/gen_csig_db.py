#!/usr/bin/env python3
"""Write src/csig_db.rs: typed signatures for imported SDK C functions that pass or return a struct.

usage: gen_csig_db.py [NAMES_FILE]          (on a Mac with an SDK; about 7 minutes)
NAMES_FILE lists C symbol names, one per line (leading underscore optional): what the x86_64 libraries export, or every
`nm -u` of the binaries to recompile. The names src/csig_db.rs already has are always kept; without the file, every name the
headers declare is tried. All headers of the SDK are read, one framework or file at a time first, since some don't compile
alone: usr/include and the frameworks for macOS, then once more for Mac Catalyst (System/iOSSupport: UIKit; Books and Clock
crashed in UIKitCore because this only read macOS frameworks). The target is an old system version, so functions Apple has
since made obsolete still count (CGWindowListCreateImage).
Each name gets an ObjC @encode of its return and parameter types (an ObjC++ template over the function type, so nothing is
linked). SIMD vector types have no @encode: a matrix is written as its columns, `Z` for a 16-byte one (rt/aot_abi.c reads it).
Entries keep the ones whose signature has a struct or union by value; variadic functions, vectors over 16 bytes and names
bridge.rs already lists by hand are left out.
"""
import concurrent.futures, os, re, subprocess, sys, tempfile

HERE = os.path.dirname(os.path.abspath(__file__))
DB = os.path.join(HERE, "src", "csig_db.rs")
SKIP_FRAMEWORKS = ("Kernel", "DriverKit", "System", "Ruby", "Tcl", "Tk")
SKIP_INCLUDE = ("c++", "kern", "libkern", "apache2", "tcl", "tk", "php", "ruby", "python", "swift", "pexpert", "IOKit")
# the C++ headers come first: some C headers redefine what they use
PRE = "#include <cstdio>\n#include <string>\n#import <Foundation/Foundation.h>\n#include <sys/types.h>\n"


NARROW = {"c": 1, "C": 1, "B": 1, "s": 2, "S": 2, "i": 4, "I": 4, "f": 4}


def packed_stack(args):
    """True if an argument narrower than 8 bytes lands on the arm64 stack. Apple arm64 packs those at
    their natural alignment, where the generic bridge copies whole 8-byte stack words."""
    gp = fp = 0
    for a in args:
        t = a.lstrip("rnNoORV")
        if t in ("f", "d"):
            fp += 1
            if fp > 8 and t == "f":
                return True
        else:
            gp += 1
            if gp > 8 and t in NARROW:
                return True
    return False


def sdk_headers(sdk, roots):
    """Every header to try, as it goes into #include: umbrellas, or a framework's headers if it has none, then usr/include"""
    out = []
    for fw in (r + "/System/Library/Frameworks" for r in roots):
        for f in sorted(os.listdir(fw)):
            name, h = f[:-10], f"{fw}/{f}/Headers"
            if not f.endswith(".framework") or name in SKIP_FRAMEWORKS:
                continue
            if os.path.exists(f"{h}/{name}.h"):
                out.append(f"<{name}/{name}.h>")
            elif os.path.isdir(h):
                out += [f"<{name}/{x}>" for x in sorted(os.listdir(h)) if x.endswith(".h")]
            sub = f"{fw}/{f}/Frameworks"
            for g in sorted(os.listdir(sub)) if os.path.isdir(sub) else []:
                if os.path.exists(f"{sub}/{g}/Headers/{g[:-10]}.h"):
                    out.append(f'"{sub}/{g}/Headers/{g[:-10]}.h"')
    inc = sdk + "/usr/include"
    for r, _, files in os.walk(inc):
        rel = os.path.relpath(r, inc)
        if rel.split("/")[0] not in SKIP_INCLUDE:
            out += [f"<{'' if rel == '.' else rel + '/'}{f}>" for f in sorted(files) if f.endswith(".h")]
    return list(dict.fromkeys(out))


ENC = """template<class T> std::string E() { const char *e = @encode(T); return *e ? e : "<" + std::to_string(sizeof(T)) + ">"; }
template<> std::string E<void>() { return "v"; }
template<class T> std::string A() { std::string s = E<T>(); return s.find("]") != std::string::npos ? s + "~" + std::to_string(sizeof(T)) : s; }
template<> std::string A<void>() { return "v"; }
template<class R, class... P> static void pr(const char *n, int v) { std::string s = A<R>(); ((s += "\\x1f" + A<P>()), ...); printf("%s\\t%d\\t%s\\n", n, v, s.c_str()); }
template<int K, class T> static void enc(const char *, T *) {}
template<int K, class R, class... P> static void enc(const char *n, R (*)(P...)) { pr<R, P...>(n, 0); }
template<int K, class R, class... P> static void enc(const char *n, R (*)(P..., ...)) { pr<R, P...>(n, 1); }
int main() {"""


def survey(d, sdk, target, roots, want):
    """name -> (variadic, [return, arguments...]) of every function the headers declare"""
    def clang(args, src):
        return subprocess.run(["clang++", "-x", "objective-c++", "-std=c++20", "-fblocks", "-w", "-ferror-limit=0", "-D_FORTIFY_SOURCE=0",
                               "-D_USE_FORTIFY_LEVEL=0", *target, *args, src], capture_output=True, text=True)

    def compiles(i, headers):
        p = f"{d}/{i}.mm"
        open(p, "w").write(PRE + "".join(f"#include {h}\n" for h in headers))
        return p if clang(["-fsyntax-only"], p).returncode == 0 else None

    heads = sdk_headers(sdk, roots)
    with concurrent.futures.ThreadPoolExecutor(8) as ex:
        good = [h for h, ok in zip(heads, ex.map(lambda x: compiles(f"one{x[0]}", [x[1]]), enumerate(heads))) if ok]
    # in groups: headers that do not go together split only their own
    groups, todo = [good[i::6] for i in range(6)], []
    while groups:
        g = groups.pop()
        p = compiles(f"group{len(todo)}", g) if g else None
        if p:
            todo.append(p)
        elif len(g) > 1:
            groups += [g[::2], g[1::2]]

    def encode(p):
        # plain C identifiers only (the list also has C++ qualified names, methods, fields)
        # NEON fp8 intrinsics: no @encode for __mfp8, and the error carries no location
        names = clang(["-fsyntax-only", "-Xclang", "-ast-list"], p).stdout.split()
        decl = sorted(n for n in set(names) if re.fullmatch(r"[A-Za-z_]\w*", n) and "mf8" not in n and (want is None or n in want))
        skip, e = set(), p[:-3] + ".enc.mm"
        for _ in range(12):
            # K makes each instantiation distinct: two vector types can mangle alike
            body = [f'#line {i + 100000}\n enc<{i}>("{n}", (decltype(&{n}))nullptr);' for i, n in enumerate(decl) if n not in skip]
            open(e, "w").write("\n".join([open(p).read(), ENC, *body, "}"]))
            r = clang(["-framework", "Foundation", "-o", e + ".bin"], e)
            if r.returncode == 0:
                return subprocess.run([e + ".bin"], capture_output=True, text=True, check=True).stdout
            # errors inside the templates name the call site in a following note
            bad = {decl[int(m) - 100000] for m in re.findall(r"\.mm:(1\d{5}):\d+: (?:error|note: in instantiation)", r.stderr)}
            if not bad:
                sys.exit(r.stderr[-2000:])
            skip |= bad
        sys.exit(f"{p}: still errors")

    with concurrent.futures.ThreadPoolExecutor(4) as ex:
        lines = "".join(ex.map(encode, todo)).splitlines()
    print(f"{' '.join(target[:2])}: {len(good)} of {len(heads)} headers, {len(set(lines))} functions", file=sys.stderr)
    return {n: (v == "1", s.split("\x1f")) for n, v, s in (l.split("\t") for l in lines)}


def columns(t):
    """A type with the vectors @encode leaves out put in ({?=[4]}~64 is a simd_float4x4: {?=ZZZZ}); None if it can't be"""
    t, _, size = t.partition("~")
    if m := re.fullmatch(r"\{(\w*|\?)=\[(\d)\]\}", t):
        n = int(m[2])
        col = {16: "Z", 8: "d", 4: "f"}.get(int(size) // n)
        return col and f"{{{m[1]}={col * n}}}"
    if m := re.fullmatch(r"<(\d+)>", t):
        return {16: "Z", 8: "d", 4: "f"}.get(int(m[1]))
    return None if re.search(r"\[\d+\]", t) else t


def main():
    old = open(DB).read()
    kept = set(re.findall(r'^    \("(\w+)", ', old, re.M))
    want = None
    if len(sys.argv) > 1:
        # one leading underscore is the symbol's, the rest the name's; $UNIX2003 and the like are variants
        want = kept | {re.sub("^_", "", l.strip()).split("$")[0] for l in open(sys.argv[1]) if l.strip()}
    # (name, "encoding") and, in NARROW_RET, (name, 'B')
    hand = set(re.findall(r"""\("([A-Za-z0-9_]+)", ["']""", open(os.path.join(HERE, "src", "bridge.rs")).read()))
    sdk = subprocess.check_output(["xcrun", "--show-sdk-path"], text=True).strip()
    ios = sdk + "/System/iOSSupport"
    with tempfile.TemporaryDirectory() as d:
        os.mkdir(d + "/mac"), os.mkdir(d + "/ios")
        sigs = survey(d + "/ios", sdk, ["-target", "arm64-apple-ios14.0-macabi", "-iframework", ios + "/System/Library/Frameworks",
                                       "-isystem", ios + "/usr/include"], [ios, sdk], want)
        sigs.update(survey(d + "/mac", sdk, ["-target", "arm64-apple-macos11.0"], [sdk], want))
    # what this SDK does not declare (an older one than the entry came from) stays as it was
    lost = kept - hand - sigs.keys()
    print(f"not declared here, kept: {' '.join(sorted(lost))}", file=sys.stderr)
    rows = [r for r in re.findall(r'^    \("(\w+)", "([^"]*)"\),', old, re.M) if r[0] in lost]
    ext = [r for r in re.findall(r"^    \(\"(\w+)\", '(.)'\),", old, re.M) if r[0] in lost]
    for n, (variadic, parts) in sigs.items():
        parts = [columns(p) for p in parts]
        if variadic or n in hand or None in parts:
            continue
        if any(p[0] in "{(" for p in parts) or packed_stack(parts[1:]):
            rows.append((n, "".join(parts)))
        elif parts[0].lstrip("rnNoORV") in ("B", "c", "C", "s", "S"):
            # a result narrower than 32 bits: x86 leaves the upper bits of eax undefined, arm64
            # callers expect it extended to 32 (the bridge extends it)
            ext.append((n, parts[0].lstrip("rnNoORV")))
    rows.sort()
    with open(DB, "w") as f:
        f.write("//! Typed signatures (return, then arguments; ObjC @encode) of SDK C functions the recompiled\n")
        f.write("//! binaries import that pass or return a struct by value. Generated by gen_csig_db.py; hand-written\n")
        f.write("//! entries in bridge.rs win over these.\n")
        f.write("pub const CSIG_DB: &[(&str, &str)] = &[\n")
        f.writelines(f'    ("{n}", "{e}"),\n' for n, e in rows)
        f.write("];\n\n")
        f.write("/// SDK C functions returning an integer narrower than 32 bits, with its @encode (B c C s S).\n")
        f.write("pub const RET_EXT_DB: &[(&str, char)] = &[\n")
        f.writelines(f"    (\"{n}\", '{e}'),\n" for n, e in sorted(ext))
        f.write("];\n")
    print(f"{len(rows)} signatures, {len(ext)} narrow results -> src/csig_db.rs")


main()
