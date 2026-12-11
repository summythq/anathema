#!/usr/bin/env python3
"""Write src/csig_db.rs: typed signatures for imported SDK C functions that pass or return a struct.

usage: gen_csig_db.py [NAMES_FILE]
NAMES_FILE lists imported C symbol names, one per line (leading underscore optional), e.g. every
`nm -u` of the binaries to recompile; without it, every name the headers declare is tried. Each name gets an ObjC @encode of its
return and parameter types (an ObjC++ template over the function type, so nothing is linked).
Entries keep the ones whose signature has a struct or union by value; variadic functions, SIMD
vector types (no @encode) and names bridge.rs already lists by hand are left out.
"""
import os, re, subprocess, sys, tempfile

HERE = os.path.dirname(os.path.abspath(__file__))
FRAMEWORKS = """Foundation AppKit CoreGraphics CoreMedia CoreVideo AVFoundation QuartzCore ImageIO Accelerate
Metal CoreText AudioToolbox CoreAudio IOKit IOSurface Security SystemConfiguration CoreLocation MapKit
SceneKit VideoToolbox CoreMIDI GameController ModelIO MetalPerformanceShaders GLKit ApplicationServices
Carbon CoreServices Network CoreBluetooth CoreWLAN OpenGL CoreImage Photos Contacts EventKit GameKit
WebKit CFNetwork DiskArbitration ServiceManagement OpenDirectory LocalAuthentication CoreML Vision
NaturalLanguage AVKit IOBluetooth ScreenCaptureKit CoreSpotlight UniformTypeIdentifiers
UserNotifications Quartz PDFKit ColorSync OSLog Speech MediaPlayer""".split()
UMBRELLA = {"IOKit": "IOKitLib"}
HEADERS = ["objc/runtime.h", "objc/message.h", "dispatch/dispatch.h", "mach/mach.h", "sys/stat.h", "math.h", "stdlib.h", "simd/simd.h"]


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


def main():
    names = None
    if len(sys.argv) > 1:
        names = sorted({l.strip().lstrip("_") if not l.startswith("__") else l.strip()[1:] for l in open(sys.argv[1]) if l.strip()})
        names = [n.split("$")[0] for n in names]
    hand = set(re.findall(r'\("([A-Za-z0-9_]+)", "', open(os.path.join(HERE, "src", "bridge.rs")).read()))
    with tempfile.TemporaryDirectory() as d:
        u = os.path.join(d, "u.mm")
        with open(u, "w") as f:
            f.writelines(f"#import <{fw}/{UMBRELLA.get(fw, fw)}.h>\n" for fw in FRAMEWORKS)
            f.writelines(f"#include <{h}>\n" for h in HEADERS)
        lst = subprocess.run(["clang++", "-x", "objective-c++", "-std=c++17", "-fsyntax-only", "-w", "-Xclang", "-ast-list", u],
                             capture_output=True, text=True).stdout.split()
        # plain C identifiers only (the list also has C++ qualified names, methods, fields)
        # NEON fp8 intrinsics: no @encode for __mfp8, and the error carries no location
        lst = {n for n in lst if re.fullmatch(r"[A-Za-z_][A-Za-z0-9_]*", n) and "mf8" not in n}
        decl = sorted(lst if names is None else set(names) & lst)
        skip = set()
        e = os.path.join(d, "e.mm")
        for _ in range(8):
            body = [f'#include "{u}"', "#include <cstdio>",
                    "template<int K, class T> static void enc(const char*, T*) {}",
                    'static void pr(const char*n, const char*r, std::initializer_list<const char*> a, int v){ printf("%s\\t%s\\t",n,r); int i=0; for(auto x:a){if(!x)break;printf(i++?"\\x1f%s":"%s",*x?x:"?");} printf("\\t%d\\n",v);}',
                    'template<int K, class R, class... A> static void enc(const char*n, R(*)(A...)) { pr(n, *@encode(R)?@encode(R):"?", {@encode(A)..., nullptr}, 0); }',
                    'template<int K, class R, class... A> static void enc(const char*n, R(*)(A..., ...)) { pr(n, *@encode(R)?@encode(R):"?", {@encode(A)..., nullptr}, 1); }',
                    "int main(){"]
            for i, n in enumerate(decl):
                if n not in skip:
                    # K makes each instantiation distinct: two vector types can mangle alike
                    body.append(f'#line {i + 100000}\n enc<{i}>("{n}", (decltype(&{n}))nullptr);')
            body.append("}")
            open(e, "w").write("\n".join(body))
            r = subprocess.run(["clang++", "-x", "objective-c++", "-std=c++17", "-w", "-ferror-limit=0", e, "-framework", "Foundation", "-o", e + ".bin"],
                               capture_output=True, text=True)
            # errors inside the templates name the call site in a following note
            bad = {decl[int(m) - 100000] for m in re.findall(r"e\.mm:(1\d{5}):\d+: (?:error|note: in instantiation)", r.stderr)}
            if r.returncode == 0:
                break
            if not bad:
                sys.exit(r.stderr[-2000:])
            skip |= bad
        out = subprocess.run([e + ".bin"], capture_output=True, text=True, check=True).stdout
    rows, ext = [], []
    for l in out.splitlines():
        n, ret, args, var = l.split("\t")
        parts = [ret] + (args.split("\x1f") if args else [])
        # "?" and "[N]" with no element type: SIMD vectors, which @encode leaves empty
        if var == "1" or n in hand or "?" in parts or re.search(r"\[\d+\]", "".join(parts)):
            continue
        if any(p[0] in "{(" for p in parts) or packed_stack(parts[1:]):
            rows.append((n, "".join(parts)))
        elif ret.lstrip("rnNoORV") in ("B", "c", "C", "s", "S"):
            # a result narrower than 32 bits: x86 leaves the upper bits of eax undefined, arm64
            # callers expect it extended to 32 (the bridge extends it)
            ext.append((n, ret.lstrip("rnNoORV")))
    rows.sort()
    with open(os.path.join(HERE, "src", "csig_db.rs"), "w") as f:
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
