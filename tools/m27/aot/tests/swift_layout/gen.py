#!/usr/bin/env python3
"""Writes the oracle's Swift programs: `gen.py OUTDIR [N] [SEED]`.

Every shape is a type of our own (or a standard library type) with a few values. The same source is built for arm64 and
x86_64; dump.swift records the bytes of every value on one side and checks the converter against them on the other.
"""
import random, sys

out, N, seed = sys.argv[1], int(sys.argv[2]) if len(sys.argv) > 2 else 600, int(sys.argv[3]) if len(sys.argv) > 3 else 1
R = random.Random(seed)
decls, shapes = [], []   # shapes: (type, [value expressions], note)

LEAVES = [  # type, values; every reference is a global of dump.swift, so that both sides know it by name
    ("K", ["k1", "k2"]), ("L", ["l1"]), ("D", ["d1"]), ("NSObject", ["o1"]), ("AnyObject", ["k1", "o1"]),
    ("Int", ["0", "1", "-1", "2"]), ("Bool", ["true", "false"]), ("UInt8", ["0", "255"]), ("Int32", ["1", "-1"]),
    ("Double", ["1.5", "0"]), ("Float", ["2.5"]), ("Int16", ["3"]),
    ("String", ['""', '"abc"']), ("[Int]", ["arr"]), ("[String: Int]", ["dict"]), ("Substring", ['Substring("ab")']),
    ("Character", ['"x"']), ("Unicode.Scalar", ['"x"']),
    ("Fn", ["Fn(f: fn)"]), ("CFn", ["CFn(f: cfn)"]), ("any P", ["px", "pk"]), ("any Q", ["qk"]),
    ("any Error", ["err"]), ("Any.Type", ["anyT"]), ("K.Type", ["kT"]), ("Any", ["anyInt", "anyKKnil", "anyKKsome", "anyBig"]),
    ("UnsafeRawPointer", ["raw"]), ("Tri", [".x", ".z"]), ("One", [".only"]), ("Weak", ["weakBox"]), ("Unown", ["unownBox"]),
    ("Unman", ["unmanBox"]), ("CGRect", ["rect"]), ("Range<Int>", ["1..<2"]), ("Box<Int>", ["boxInt"]),
    ("Mirror1", ["Mirror1(a: k1, b: nil)"]), ("ObjE", [".p", ".q"]), ("any P.Type", ["metaP"]), ("CFString", ["cfs"]), ("(any Sub & Q)", ["subQ"]), ("(any NSObject & Q)", ["nsQ"]), ("Block", ["Block(f: blk)"]), ("Date", ["Date(timeIntervalSinceReferenceDate: 5)"]), ("UUID", ["uuid"]), ("Data", ["Data()", "Data([1, 2])"]), ("Set<Int>", ["set1"]), ("GC<K>", ["gck"]), ("(any P).Type", ["pT"]),
]
REFS = [l for l in LEAVES if l[0] in ("K", "L", "D", "NSObject", "AnyObject", "String", "[Int]", "any Q", "any Error", "Box<Int>")]

def opt(t):
    ty, vs = t
    return ("Optional<%s>" % ty, ["Optional<%s>.none" % ty] + ["Optional<%s>.some(%s)" % (ty, v) for v in vs])

def pick(vs, n=3): return vs if len(vs) <= n else [vs[0]] + R.sample(vs[1:], n - 1)

def struct(ts):
    n = "S%d" % len(decls)
    decls.append("struct %s { %s }" % (n, "; ".join("var f%d: %s" % (i, t[0]) for i, t in enumerate(ts))))
    return (n, ["%s(%s)" % (n, ", ".join("f%d: %s" % (i, R.choice(t[1]) if j else t[1][0]) for i, t in enumerate(ts))) for j in range(4)])

def tup(ts):
    ty = "(%s)" % ", ".join(t[0] for t in ts)
    return (ty, ["((%s) as %s)" % (", ".join(R.choice(t[1]) if j else t[1][0] for t in ts), ty) for j in range(3)])

def enum(ts, empties, indirect=()):
    n = "E%d" % len(decls)
    cs = ["%scase p%d(%s)" % ("indirect " if i in indirect else "", i, t[0]) for i, t in enumerate(ts)]
    if empties: cs.append("case " + ", ".join("e%d" % i for i in range(empties)))
    decls.append("enum %s { %s }" % (n, "; ".join(cs)))
    vs = [] if indirect else ["%s.p%d(%s)" % (n, i, v) for i, t in enumerate(ts) for v in pick(t[1], 2)]
    es = list(range(empties)) if empties <= 4 else [0, 1, empties // 2, empties - 1]
    return (n, vs + ["%s.e%d" % (n, i) for i in es])

def gen(name, ts): return ("%s<%s>" % (name, ", ".join(t[0] for t in ts)), None)
def gstruct(a, b): return ("G2<%s, %s>" % (a[0], b[0]), ["G2<%s, %s>(a: %s, b: %s)" % (a[0], b[0], R.choice(a[1]), R.choice(b[1])) for _ in range(3)])
def genum(a, b):
    n = "GE<%s, %s>" % (a[0], b[0])
    return (n, ["%s.a(%s)" % (n, v) for v in pick(a[1], 2)] + ["%s.b(%s)" % (n, v) for v in pick(b[1], 2)] + [n + ".c", n + ".d"])
def result(a): return ("Result<%s, any Error>" % a[0], ["Result<%s, any Error>.success(%s)" % (a[0], a[1][0]), "Result<%s, any Error>.failure(err)" % a[0]])

def add(t): shapes.append((t[0], pick(t[1], 7)))

# the shapes of the design note, each with one to three more Optionals around it
for l in LEAVES:
    add(l)
    o = l
    for _ in range(3): o = opt(o); add(o)
S2 = enum([LEAVES[0], LEAVES[1]], 2)
O2 = enum([("NSObject", ["o1"]), ("NSString", ["ns1"])], 1)
P17 = enum([LEAVES[0]] * 17, 0)
H = enum([LEAVES[0], LEAVES[1]], 0)
for t in (S2, O2, P17, H):
    add(t); o = opt(t); add(o); add(opt(o))
for np in (2, 3, 5, 8, 9, 16, 17, 31, 40, 127, 129): # tags that fill or overflow the spare bits
    t = enum([LEAVES[0]] * np, np % 3); add(t); add(opt(t))
for ne in (1, 2, 3, 255, 256, 300):
    for l in (LEAVES[0], LEAVES[6], LEAVES[5], LEAVES[12]):
        t = enum([l], ne); add(t); add(opt(opt(t)))
    t = enum([LEAVES[0], LEAVES[6]], ne); add(t); add(opt(t))
for n in (2, 3, 4): # payloads of several references: more than 32 common spare bits
    s = struct([LEAVES[0]] * n); t = enum([s, s], 3); add(t); add(opt(t)); add(opt(opt(t)))
add(enum([opt(opt(LEAVES[0])), LEAVES[0]], 1, indirect=(0,)))  # a box we can't reach: must be refused
add(enum([LEAVES[0], LEAVES[5]], 2, indirect=(1,)))
KK = opt(opt(LEAVES[0]))
add(("[%s]" % KK[0], ["[%s]()" % KK[0]])); add(("Box<%s>" % KK[0], ["boxKK"])) # refused as well
add(("Phantom<%s>" % KK[0], ["Phantom<%s>(x: 1)" % KK[0]]))
add(("Pack<Int, %s>" % KK[0], ["Pack<Int, %s>(content: (1, nil))" % KK[0], "Pack<Int, %s>(content: (1, .some(nil)))" % KK[0]]))

def rnd(d):
    if d <= 0: return R.choice(REFS) if R.random() < .55 else R.choice(LEAVES[:-1])  # not (any P).Type: Mirror itself crashes on it inside an enum
    c = R.random()
    if c < .38: return opt(rnd(d - 1))
    if c < .53: return struct([rnd(d - 1) for _ in range(R.randint(1, 4))])
    if c < .60: return tup([rnd(d - 1) for _ in range(R.randint(2, 3))])
    if c < .72: return enum([rnd(d - 1)], R.choice((0, 1, 1, 2, 3, 5)))
    if c < .87: return enum([rnd(d - 1) for _ in range(R.randint(2, 4))], R.choice((0, 0, 1, 2, 3, 9)))
    if c < .93: return gstruct(rnd(d - 1), rnd(d - 1))
    if c < .98: return genum(rnd(d - 1), rnd(d - 1))
    return result(rnd(d - 1))
fixed = len(shapes)
while len(shapes) < N: add(rnd(R.choice((1, 2, 2, 3, 3, 4))))

names = {}
with open(out + "/decls.swift", "w") as f:
    f.write("import CoreGraphics\nimport Foundation\n" + "\n".join(decls) + "\n")
PER = 60
parts = [shapes[i:i + PER] for i in range(0, len(shapes), PER)]
for p, part in enumerate(parts):
    with open("%s/part%d.swift" % (out, p), "w") as f:
        f.write("import CoreGraphics\nimport Foundation\n")
        for i, (t, vs) in enumerate(part):
            n = p * PER + i
            f.write("@inline(never) func shape%d() {\n" % n)
            for j, v in enumerate(vs): f.write("  shape(%d, %d) { p in (p as UnsafeMutablePointer<%s>).initialize(to: %s) }\n" % (n, j, t, v))
            f.write("}\n")
        f.write("func part%d() { %s }\n" % (p, "; ".join("shape%d()" % (p * PER + i) for i in range(len(part)))))
with open(out + "/all.swift", "w") as f:
    f.write("func allShapes() { %s }\n" % "; ".join("part%d()" % p for p in range(len(parts))))
with open(out + "/names.txt", "w") as f:
    for i, (t, _) in enumerate(shapes): f.write("%d %s\n" % (i, t))
print(len(shapes), "shapes,", fixed, "of them fixed")
