#!/usr/bin/env python3
"""Write src/swift_private_db.rs: how the types of libraries without a public Swift interface reach a function (src/swift_sig.rs).

usage: gen_swift_private_types.py CACHE NAMES_FILE > src/swift_private_db.rs
CACHE is the x86_64 shared cache (dyld_shared_cache_x86_64, its parts beside it). NAMES_FILE lists the types to look up,
as `m27aot --dump-swift-types PROGRAM` prints them for all programs: V, O or P and the type's path.

Only data is read, in the format the Swift project documents (docs/ABI/TypeMetadata.rst, include/swift/ABI): the exported
metadata and descriptor of a type, the value witness table's size, flags and number of extra inhabitants, the types and
offsets of a struct's fields. No code.

A struct or enum a library may still change is passed by address. Its value witnesses say so: the compiler sets
IsAddressableForDependencies for it, and IsIncomplete where the size itself is only known at run time. The first is also
set for a type with a String or a Data in it, @frozen or not. In a library built for library evolution (it exports
method descriptors or dispatch thunks) such a type gets "~" and its pieces: an address or those, the calls have to tell.
The other types go in pieces; a struct is taken apart field by field and has to come out at the offsets and the size of its metadata.
What can't be worked out gets "?" and isn't listed. CHECK=1 compares with src/swift_types_db.rs, which comes from
the public interfaces, and writes nothing.
"""
import bisect, glob, mmap, os, re, struct, sys

HERE = os.path.dirname(os.path.abspath(__file__))
CACHE, NAMES = sys.argv[1:3]
ADDRESSABLE, INCOMPLETE = 0x2000000, 0x400000
SIZE = {"p": 8, "q": 8, "w": 8, "d": 8, "l": 4, "f": 4, "h": 2, "c": 1, "b": 1}

maps = []
for path in sorted(glob.glob(CACHE + "*")):
    f = open(path, "rb")
    if f.read(4) != b"dyld":
        continue
    m = mmap.mmap(f.fileno(), 0, access=mmap.ACCESS_READ)
    off, n = struct.unpack_from("<II", m, 0x138)
    for i in range(n):
        addr, size, at, slide, ssize = struct.unpack_from("<5Q", m, off + 56 * i)
        mask = add = 0
        if ssize and struct.unpack_from("<I", m, slide)[0] == 2:
            mask, add = struct.unpack_from("<QQ", m, slide + 24)
        maps.append((addr, size, at, m, mask, add))
maps.sort(key=lambda e: e[0])
starts = [e[0] for e in maps]

def place(va):
    i = bisect.bisect_right(starts, va) - 1
    if i < 0 or va >= maps[i][0] + maps[i][1]:
        raise ValueError(f"{va:#x} is not in the cache")
    return maps[i], maps[i][2] + va - maps[i][0]

def get(fmt, va):
    e, o = place(va)
    return struct.unpack_from("<" + fmt, e[3], o)

def ptr(va):
    e, o = place(va)
    v = struct.unpack_from("<Q", e[3], o)[0]
    v &= ~e[4]
    return v + e[5] if v else 0

def rel(va):
    d = get("i", va)[0]
    return va + d if d else 0

def rel_maybe_indirect(va):
    d = get("i", va)[0]
    return 0 if not d else ptr(va + (d & ~1)) if d & 1 else va + d

def cstr(va):
    e, o = place(va)
    return e[3][o:e[3].find(b"\0", o)]

def images():
    e = next(e for e in maps if e[2] == 0)
    m = e[3]
    off, n = struct.unpack_from("<II", m, 0x1C0)
    for i in range(n):
        va, _, _, p, _ = struct.unpack_from("<QQQII", m, off + 32 * i)
        yield va, m[p:m.find(b"\0", p)].decode()

def exports(base):
    ncmds, _ = get("II", base + 16)
    at, linkedit, trie = base + 32, None, None
    for _ in range(ncmds):
        cmd, size = get("II", at)
        if cmd == 0x19 and get("16s", at + 8)[0].rstrip(b"\0") == b"__LINKEDIT":
            linkedit = get("4Q", at + 24)
        elif cmd == 0x80000033:
            trie = get("II", at + 8)
        elif cmd in (0x22, 0x80000022):
            trie = trie or get("II", at + 40)
        at += size
    if not trie or not trie[1]:
        return
    e, o = place(linkedit[0] + trie[0] - linkedit[2])
    b = e[3][o:o + trie[1]]
    def uleb(o):
        r = s = 0
        while True:
            x = b[o]
            o += 1
            r |= (x & 127) << s
            s += 7
            if x < 128:
                return r, o
    todo = [(0, b"")]
    while todo:
        o, name = todo.pop()
        # nothing but Swift's symbols
        if name and not b"_$s".startswith(name[:3]):
            continue
        n, o = uleb(o)
        if n:
            flags, q = uleb(o)
            if not flags & 8:
                yield name.decode(), base + uleb(q)[0]
        o += n
        kids = b[o]
        o += 1
        for _ in range(kids):
            end = b.index(b"\0", o)
            kid, nxt = uleb(end + 1)
            todo.append((kid, name + b[o:end]))
            o = nxt

def context(d):
    """The path of a context descriptor, as swift_demangle::path writes it."""
    kind = get("I", d)[0] & 31
    if kind == 1:
        # an extension: the type it extends
        t = rel(d + 8)
        c = get("B", t)[0]
        if c not in (1, 2):
            raise ValueError("an extension of something else")
        t = rel(t + 1)
        return context(ptr(t) if c == 2 else t)
    if kind not in (0, 3, 16, 17, 18):
        raise ValueError(f"context of kind {kind}")
    name = cstr(rel(d + 8)).decode()
    return name if kind == 0 else context(rel_maybe_indirect(d + 4)) + "." + name

def named(d):
    try:
        return context(d)
    except ValueError:
        return ""

def layout(l):
    at, offs, align = 0, [], 1
    for c in l:
        z = SIZE[c]
        at = -(-at // z) * z
        offs.append(at)
        at += z
        align = max(align, z)
    return at, align, offs

def optional(l):
    if l.startswith("~"):
        o = optional(l[1:])
        return o if o == "?" else "~" + o
    if l in ("?", "@", ""):
        return l or "?"
    n = layout(l)[0]
    if "p" in l or "b" in l:
        return ints(n, 1)
    if "q" in l:
        return ints(n, 0)
    return "?" if n % 8 == 0 and n > 24 else ints(n, 0) + "b"

def ints(n, spare):
    """A value handled as whole numbers. Its last letter says whether it has invalid values."""
    l = "w" * (n // 8) + {0: "", 1: "c", 2: "h", 3: "hc", 4: "l", 5: "lc", 6: "lh", 7: "lhc"}[n % 8]
    if spare and l:
        if l[-1] not in "wc":
            return "?"
        l = l[:-1] + {"w": "p", "c": "b"}[l[-1]]
    return l

BUILTIN = {"b": "b", "i": "w", "u": "w", "d": "d", "f": "f", "S": "wp", "J": "wp", "V": "q", "v": "q", "O": "q"}
STDLIB = {"s5Int64V": "w", "s6UInt64V": "w", "s5Int32V": "l", "s6UInt32V": "l", "s5Int16V": "h", "s6UInt16V": "h", "s4Int8V": "c", "s5UInt8V": "c",
          "12CoreGraphics7CGFloatV": "d", "14CoreFoundation7CGFloatV": "d", "So6CGSizeV": "dd", "So7CGPointV": "dd", "So6CGRectV": "dddd"}

def field(va):
    """The letters of a field's type from its mangled name with symbolic references, "?" if it isn't one of the easy ones."""
    e, o = place(va)
    m, start, parts = e[3], o, []
    while m[o]:
        c = m[o]
        if 1 <= c <= 0x17:
            at = va + o - start + 1
            parts.append((c, at + get("i", at)[0]))
            o += 5
        elif 0x18 <= c <= 0x1F:
            return "?"
        else:
            parts.append(chr(c))
            o += 1
    n = 0
    while len(parts) >= 2 and parts[-2:] == ["S", "g"]:
        parts, n = parts[:-2], n + 1
    if not parts:
        return "?"
    s = "".join(p if isinstance(p, str) else "\x01" for p in parts)
    if isinstance(parts[0], tuple):
        c, t = parts[0]
        d = ptr(t) if c == 2 else t if c == 1 else 0
        if not d:
            return "?"
        kind = get("I", d)[0] & 31
        name = named(d)
        # one the public interface has, else a class, generic or not
        l = SCALARS[name] if name in SCALARS else types[name] if name in types else "p" if kind == 16 and (len(parts) == 1 or s[1] == "y" and s[-1] == "G") else of(d) if len(parts) == 1 and kind in (17, 18) else "?"
    elif re.fullmatch(r"S[ahD].*G|S[ay].*G", s) and "\x02" not in s and nested(s):
        l = "p"
    elif re.fullmatch(r"So\d+\w+C", s) and re.match(r"So(\d+)", s) and len(s) == 2 + len(re.match(r"So(\d+)", s)[1]) + int(re.match(r"So(\d+)", s)[1]) + 1:
        l = "p"
    elif len(s) == 2 and s[0] == "S" and s[1] in BUILTIN:
        l = BUILTIN[s[1]]
    else:
        l = STDLIB.get(s, "?")
    for _ in range(n):
        l = optional(l)
    return l

def nested(s):
    """One array, set or dictionary from the first letter to the last: its G is the only one outside."""
    if not re.match(r"S[ahD]y", s):
        return False
    depth = 0
    for i, c in enumerate(s):
        depth += (c == "y") - (c == "G")
        if depth == 0 and c == "G" and i + 1 < len(s):
            return False
    return depth == 0

SCALARS = {"Swift." + n: l for l, ns in {"b": "Bool", "w": "Int UInt Int64 UInt64", "l": "Int32 UInt32", "h": "Int16 UInt16", "c": "Int8 UInt8",
           "d": "Double", "f": "Float", "wp": "String", "ww": "Duration", "q": "ObjectIdentifier OpaquePointer"}.items() for n in ns.split()}
metadata, known, evolving, flagged, text = {}, {}, set(), set(), {}

def fields_of(d):
    f = rel(d + 16)
    return [rel(f + 16 + 12 * i + 4) for i in range(get("I", f + 12)[0])] if f else []

def has_text(d):
    """Whether a String or a Data in it, or a type that can't be looked into, may be why the type is addressable."""
    if d not in text:
        text[d] = named(d) == "Foundation.Data"
        text[d] = text[d] or any(t and text_in(t) for t in fields_of(d))
    return text[d]

def text_in(va):
    e, o = place(va)
    m, start, s = e[3], o, b""
    while m[o]:
        c = m[o]
        if 1 <= c <= 0x1F:
            at = va + o - start + 1
            if c > 2:
                return True
            d = at + get("i", at)[0]
            d = ptr(d) if c == 2 else d
            if not d or get("I", d)[0] & 31 in (17, 18) and (d not in metadata or has_text(d)):
                return True
            o += 5
        else:
            s += m[o:o + 1]
            o += 1
    return b"SS" in s or b"Foundation4DataV" in s

def of(d):
    """The letters of the struct or enum with the descriptor d."""
    if d not in known:
        known[d] = "?"
        known[d] = work_out(d)
    return known[d]

def work_out(d):
    va = metadata.get(d)
    if va is None:
        return "?"
    vw = ptr(va - 8)
    size, _, flags, spare = get("QQII", vw + 64)
    if flags & INCOMPLETE or flags & ADDRESSABLE and not has_text(d):
        return "@"
    l = "?" if flags & 0xFF > 7 else ints(size, spare) if get("I", d)[0] & 31 == 18 else pieces(d, va, size)
    # a library whose compiler didn't set the flag yet says nothing by its absence (GeoToolbox)
    module = named(d).split(".")[0]
    if (flags & ADDRESSABLE or module not in flagged) and (not module or module in evolving):
        # more than four pieces go by address too
        return "@" if l == "@" or size > 32 else "?" if l == "?" else "~" + l.strip("~")
    return l

def pieces(d, va, size):
    """A struct, field by field; with "~" in front if one of them may make it go by address."""
    n, vector = get("II", d + 20)
    offs = get(f"{n}I", va + 8 * vector) if n else ()
    fields = fields_of(d)
    if not n:
        return "" if size == 0 else "?"
    if len(fields) != n:
        return "?"
    out, either = "", False
    for off, t in zip(offs, fields):
        l = field(t)
        if l in ("?", "@"):
            return l
        either |= l.startswith("~")
        l = l.strip("~")
        if l and layout(out + l)[2][len(out)] != off or l and off % layout(l)[1]:
            return "?"
        out += l
    return ("~" if either else "") + out if layout(out)[0] == size else "?"

def public():
    text = open(os.path.join(HERE, "src/swift_types_db.rs")).read()
    part = lambda name: text[text.index("pub const " + name):].split("];")[0]
    return dict(re.findall(r'\("([^"]+)", "([^"]*)"\)', part("TYPES"))), set(re.findall(r'"([^"]+)"', part("RESILIENT")))

check = os.environ.get("CHECK")
types, resilient = public()
want = {}
for l in open(NAMES):
    k, n = l.rstrip("\n").split(" ", 1)
    want[n] = k
evolving |= resilient
found, protos = {}, {}
for base, path in images():
    # the same library for Mac Catalyst has types of the same names
    if path.startswith("/System/iOSSupport/"):
        continue
    for name, va in exports(base):
        try:
            if name[-2:] in ("Tj", "Tq"):
                m = re.match(r"_\$s(\d+)", name)
                evolving.add(name[m.end():m.end() + int(m[1])] if m else "Swift")
            elif name.endswith("Mp"):
                n = context(va)
                if n in want:
                    protos[n] = (get("I", va)[0] >> 16) & 1
            elif re.search(r"[VO]N$", name) and get("Q", va)[0] in (0x200, 0x201):
                d = ptr(va + 8)
                metadata[d] = va
                n = context(d)
                if get("I", ptr(va - 8) + 80)[0] & ADDRESSABLE:
                    flagged.add(n.split(".")[0])
                if n in want:
                    found.setdefault(n, set()).add(d)
        except (ValueError, UnicodeDecodeError):
            continue
table = {}
for n, ds in found.items():
    ls = {of(d) for d in ds}
    table[n] = ls.pop() if len(ls) == 1 else "?"
if check:
    same = lambda a, b: a.translate(LOOSE) == b.translate(LOOSE)
    LOOSE = str.maketrans("qb", "wc")
    for n in sorted(table):
        if n in types and types[n] != "?" and table[n] != "?":
            print("same" if same(types[n], table[n].strip("~")) else "DIFFERS", n, types[n], table[n])
        elif n not in types and n.split(".")[0] in resilient and table[n] != "?":
            print("same" if table[n][:1] in ("@", "~") else "DIFFERS", n, "address", table[n])
    sys.exit()
# a public one only where its fields don't add up to its size (a tuple among them)
agrees = lambda n, l: n in types and (l[:1] in ("@", "~") or types[n] != "?" and layout(types[n])[0] == layout(l)[0])
rows = {n: l for n, l in table.items() if l != "?" and not agrees(n, l) and not (l[:1] in ("@", "~") and n.split(".")[0] in resilient)}
print("//! Generated by gen_swift_private_types.py from the Swift metadata of macOS 27.3's x86_64 shared cache.\n")
print("/// Structs and enums without a public interface, in the letters of swift_sig::letters; \"@\": passed by address, \"~...\": by address or as this.")
print("pub const TYPES: &[(&str, &str)] = &[")
for n in sorted(rows):
    print(f'    ("{n}", "{rows[n]}"),')
print("];\n\n/// Protocols only a class can conform to, and those anything can.")
for name, bit in (("OBJECT_PROTOCOLS", 0), ("VALUE_PROTOCOLS", 1)):
    print(f"pub const {name}: &[&str] = &[")
    for n in sorted(n for n, b in protos.items() if b == bit):
        print(f'    "{n}",')
    print("];")
print(f"{len(want)} types asked, {len(rows)} of {len(table)} found ones listed, {len(protos)} protocols", file=sys.stderr)
print("not worked out:", *sorted(n for n, l in table.items() if l == "?"), file=sys.stderr)
print("not found:", *sorted(set(want) - set(table) - set(protos)), file=sys.stderr)
