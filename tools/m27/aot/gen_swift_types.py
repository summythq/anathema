#!/usr/bin/env python3
"""Write src/swift_types_db.rs: how the public Swift and C types reach a function (src/swift_sig.rs).

usage: gen_swift_types.py SDK NAMES_FILE > src/swift_types_db.rs
NAMES_FILE lists imported symbol names; only the C types that occur in them (`So...V`, `...O`, `...a`) are looked up.

Everything comes from the macOS SDK. A module with a .swiftinterface is built for library evolution, so a struct or enum
of it is passed by address unless the interface says @frozen; then the interface lists its stored fields. C types are
measured by clang (@encode). A frozen type whose fields can't be worked out gets "?": not known, never a guess.
"""
import glob, os, re, subprocess, sys

SDK, NAMES = sys.argv[1:3]
BASE = {"Bool": "b", "Int": "w", "UInt": "w", "Int64": "w", "UInt64": "w", "Int32": "l", "UInt32": "l", "Int16": "h",
        "UInt16": "h", "Int8": "c", "UInt8": "c", "Double": "d", "Float": "f", "String": "wp", "Character": "wp",
        "UnsafeRawPointer": "q", "UnsafeMutableRawPointer": "q", "OpaquePointer": "q", "ObjectIdentifier": "q",
        "AnyObject": "p", "UnsafeRawBufferPointer": "ww", "UnsafeMutableRawBufferPointer": "ww"}
frozen, resilient, classes, protos, home = {}, set(), set(), {}, {}

def flavour(d):
    for want in ("arm64e-apple-macos.swiftinterface", "arm64-apple-macos.swiftinterface", "x86_64-apple-macos.swiftinterface"):
        if os.path.exists(os.path.join(d, want)):
            return os.path.join(d, want)

files = {}
for pat in ("System/Library/Frameworks/*.framework/**/*.swiftmodule", "usr/lib/swift/*.swiftmodule", "System/Library/SubFrameworks/*.framework/**/*.swiftmodule", "System/Library/PrivateFrameworks/*.framework/**/*.swiftmodule"):
    for d in glob.glob(os.path.join(SDK, pat), recursive=True):
        f = flavour(d)
        if f:
            files.setdefault(os.path.basename(d)[:-len(".swiftmodule")], f)

DECL = re.compile(r"^(?P<pre>(?:@[\w.]+(?:\([^)]*\))?\s+|(?:public|open|final|indirect|nonisolated|package|internal|usableFromInline)\s+)*)(?P<k>struct|enum|class|protocol|extension|actor)\s+(?P<n>[\w.`]+)(?P<rest>.*)$")
for mod, f in files.items():
    # Swift 6.4 writes Module::Type
    text = re.sub(r"(\w)::(\w)", r"\1.\2", open(f, errors="replace").read())
    if "-enable-library-evolution" not in text:
        continue
    resilient.add(mod)
    stack, attrs = [], ""
    for line in text.split("\n"):
        s = line.strip()
        ind = len(line) - len(line.lstrip())
        # declarations are indented by two a level; what else a line may hold can start anywhere
        if s.startswith("}") or DECL.match(s):
            while stack and stack[-1][2] >= ind:
                stack.pop()
        if s.startswith(("//", "#", "import ")):
            continue
        if s.startswith("@") and not DECL.match(s) and not re.search(r"\b(var|let|func|init|case|subscript|typealias)\b", s):
            attrs += " " + s
            continue
        m = DECL.match(s)
        if m and s.endswith(("{", "}")):
            name = m["n"].replace("`", "")
            own = attrs + " " + m["pre"]
            outer = stack[-1][0] if stack else None
            if m["k"] == "extension":
                q = name if name.split(".")[0] in files else mod + "." + name
            else:
                q = (outer or mod) + "." + name
            if line[0] == " " and not outer:
                sys.exit(f"{f}: lost track at {s}")
            orig = re.search(r'_originallyDefinedIn\(module: "(\w+)", macOS', own)
            home_mod = orig.group(1) if orig and m["k"] != "extension" else None
            if home_mod:
                home[q] = home_mod + q[len(q.split(".")[0]):]
            if m["k"] in ("struct", "enum"):
                if "@frozen" in own:
                    frozen[q] = [m["k"], [], "<" in m["rest"].split(":")[0].split("{")[0]]
            elif m["k"] in ("class", "actor"):
                classes.add(q)
            elif m["k"] == "protocol":
                inh = m["rest"].split("{")[0].split(" where ")[0].lstrip(" :")
                inh = re.sub(r"^<[^>]*>\s*:?", "", inh)
                protos[q] = [x.strip() for x in re.split(r"[,&]", inh) if x.strip()]
            if s.endswith("{"):
                stack.append((q, m["k"], ind))
            attrs = ""
            continue
        attrs = "" if not s.startswith("@") else attrs
        if stack and ind == stack[-1][2] + 2 and stack[-1][0] in frozen and stack[-1][1] in ("struct", "enum"):
            e = frozen[stack[-1][0]]
            v = re.match(r"^(?:(?:@[\w.]+(?:\([^)]*\))?|public|internal|private|final|nonisolated|package|(?:public|internal|private)\(set\)|unowned\(unsafe\)|unowned|weak)\s+)*(?:var|let)\s+(\w+)\s*:\s*(.*)$", s)
            if e[0] == "struct" and v and " static " not in " " + s:
                t = v[2]
                if "@_hasStorage" in s:
                    t = t.split("{")[0]
                if not t.endswith("{") and not re.search(r"\{\s*(get|_read|@|borrow)", t):
                    e[1].append(re.sub(r"\s+=.*", "", t))
            if e[0] == "enum" and re.match(r"^(indirect\s+)?case\s", s):
                e[1].append(s)
            if e[0] == "enum" and re.match(r"^@.*\bcase\s", s):
                e[1].append(s)

def object_protocol(q, seen=()):
    for x in protos.get(q, []):
        if x in ("AnyObject", "Swift.AnyObject") or x in classes or x in ("ObjectiveC.NSObjectProtocol", "ObjectiveC.NSObject"):
            return True
        if x in protos and x not in seen and object_protocol(x, seen + (x,)):
            return True
    return False

def c_types(names):
    if not names:
        return {}
    import tempfile
    head = "#pragma clang diagnostic ignored \"-Weverything\"\n#import <Foundation/Foundation.h>\n#import <AppKit/AppKit.h>\n#import <CoreMedia/CoreMedia.h>\n#import <CoreLocation/CoreLocation.h>\n#import <AVFoundation/AVFoundation.h>\n#import <Contacts/Contacts.h>\n#import <EventKit/EventKit.h>\n#import <MapKit/MapKit.h>\n#import <UserNotifications/UserNotifications.h>\n#import <Security/Security.h>\n#import <Network/Network.h>\n"
    names, ok = sorted(names), {}
    d = tempfile.mkdtemp(dir=os.environ.get("TMPDIR"))
    src = os.path.join(d, "t.m")
    while names:
        # one global with its encoding per type; clang names the ones it doesn't know
        open(src, "w").write(head + "".join(f"extern const char e_{n}[]; const char e_{n}[] = @encode({n});\n" for n in names))
        r = subprocess.run(["clang", "-target", "arm64-apple-macos27", "-isysroot", SDK, "-fblocks", "-ferror-limit=0", "-S", "-emit-llvm", "-o", "-", src],
                           capture_output=True, text=True)
        bad = {names[int(m) - head.count("\n") - 1] for m in re.findall(r"t\.m:(\d+):\d+: error", r.stderr) if int(m) > head.count("\n")}
        if r.returncode == 0:
            ok = dict(re.findall(r'@e_(\w+) = .*?c"(.*?)\\00"', r.stdout))
            break
        if not bad:
            sys.exit(r.stderr[:3000])
        names = [n for n in names if n not in bad]
    os.unlink(src)
    os.rmdir(d)
    return ok

ENC = {"q": "w", "Q": "w", "i": "l", "I": "l", "s": "h", "S": "h", "c": "c", "C": "c", "B": "c", "d": "d", "f": "f", "@": "p", "#": "p", ":": "q", "*": "w"}
def c_letters(e):
    e = re.sub(r"[rnNoORV]", "", e) if not e.startswith("{") else e
    out, i = "", 0
    while i < len(e):
        c = e[i]
        if c == "{":
            j = e.find("=", i)
            if j < 0:
                return "?"
            i = j + 1
            continue
        if c == "}":
            i += 1
            continue
        if c == "^":
            out += "w"
            i += 1
            if e[i] in "{(":
                n, i = 1, i + 1
                while n:
                    n += {"{": 1, "(": 1, "}": -1, ")": -1}.get(e[i], 0)
                    i += 1
            else:
                while e[i] == "^":
                    i += 1
                i += 1
            continue
        if c == "@" and e[i + 1:i + 2] == "?":
            out += "p"
            i += 2
            continue
        if c not in ENC:
            return "?"  # unions, bit fields, arrays
        out += ENC[c]
        i += 1
    return out

names = open(NAMES).read()
want = {("CGRect", "V"), ("CGPoint", "V"), ("CGSize", "V")}
for m in re.finditer(r"So(\d+)", names):
    n = names[m.end():m.end() + int(m[1])]
    k = names[m.end() + int(m[1]):][:1]
    if k and k in "VOa" and re.fullmatch(r"\w+", n):
        want.add((n, k))
# Swift renames some C types: NSNotificationName stays, a `Ref` goes
c = c_types({n for n, _ in want})
print("C types not in the SDK:", *sorted(n for n, _ in want if n not in c), file=sys.stderr)
types = {}
for n, k in want:
    if n in c:
        l = c_letters(c[n])
        # an enum's invalid values are allowed in C, so Swift counts none; a string constant type is one object
        types["__C." + n] = l

def resolve(t, mod, scope, depth=0):
    t = t.strip()
    t = re.sub(r"^(__owned|__shared|@escaping|@Sendable|nonisolated\(unsafe\))\s+", "", t)
    if depth > 8:
        return None
    if t.endswith("?"):
        l = resolve(t[:-1], mod, scope, depth + 1)
        if l in ("p", "wp"):
            return l
        return {"q": "w", "b": "b", "w": "wc", "d": "wc"}.get(l)
    if "->" in t:
        return "pq" if not t.startswith("@convention") else "p"
    t = t.replace("Swift.", "", 1) if t.startswith("Swift.") else t
    if t in BASE:
        return BASE[t]
    if re.match(r"^\[.*\]$", t) or re.match(r"^(Array|ContiguousArray|Dictionary|Set|Unmanaged|_ContiguousArrayStorage)<", t):
        return "p"
    if re.match(r"^Unsafe(Mutable)?Pointer<", t):
        return "q"
    if re.match(r"^Unsafe(Mutable)?BufferPointer<", t):
        return "ww"
    if t in ("Builtin.RawPointer",):
        return "q"
    if t in ("Builtin.NativeObject", "Builtin.BridgeObject", "Builtin.AnyObject"):
        return "p"
    b = t.split("<")[0]
    if b in ("CoreFoundation.CGFloat", "CoreGraphics.CGFloat", "CGFloat"):
        return "d"
    cands = [b, mod + "." + b] + [scope.rsplit(".", i)[0] + "." + b for i in range(0, scope.count(".") + 1)]
    for q in cands:
        if q in classes:
            return "p"
        if q in frozen and "<" not in t:
            return fields(q, depth + 1)
    return None

def fields(q, depth=0):
    k, f, generic = frozen[q]
    if k == "enum":
        names = [x for c in f for x in re.sub(r".*?\bcase\s+", "", c).split(",")]
        if any("(" in c for c in f):
            return None
        # cases only: one byte with many invalid values, nothing for a single case
        return "" if len(names) < 2 else "b" if len(names) < 200 else None
    out = ""
    for t in f:
        l = resolve(t, q.split(".")[0], q, depth)
        if l is None:
            return None
        out += l
    return out if f else None

for q in frozen:
    l = None if frozen[q][2] else fields(q)
    if q.startswith("Swift.") and q.split(".")[1] in BASE:
        continue
    for n in {q, home.get(q, q)}:
        types[n] = "?" if l is None else l
# CGFloat moved from CoreGraphics to CoreFoundation; old names keep the old module
types["CoreGraphics.CGFloat"] = types["CoreFoundation.CGFloat"] = "d"
types.setdefault("ObjectiveC.Selector", "q")
types["ObjectiveC.ObjCBool"] = "c"
types["Foundation.Data"] = "wp"
obj = {n for q in protos if object_protocol(q) for n in (q, home.get(q, q))}
mods = resilient | {h.split(".")[0] for h in home.values()}
print("//! Generated by gen_swift_types.py from the macOS 27.3 SDK's Swift interfaces and C headers.\n")
print("/// Swift modules built for library evolution: their structs and enums go by address unless TYPES has them.")
print("pub const RESILIENT: &[&str] = &[")
for m in sorted(mods):
    print(f'    "{m}",')
print("];\n\n/// Their protocols that only objects conform to.\npub const OBJECT_PROTOCOLS: &[&str] = &[")
for m in sorted(obj):
    print(f'    "{m}",')
print("];\n\n/// @frozen and C types with their fields (letters: swift_sig.rs), \"?\" where they aren't known.")
print("pub const TYPES: &[(&str, &str)] = &[")
for q in sorted(types):
    print(f'    ("{q}", "{types[q]}"),')
print("];")
