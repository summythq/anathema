// The oracle: `dump OUT` writes the bytes of every value as this architecture lays it out; `check IN FIXTURE` reads the
// other side's bytes, converts both ways and compares byte for byte. Pointers are written by name, since every process
// has its own.
import CoreGraphics
import Foundation
#if LIVE
import See
#endif

final class K { var v = 7; init() {} }
final class L { var v = 9; init() {} }
final class D: NSObject { var v = 11 }
final class Box<T> { var x: T; init(_ x: T) { self.x = x } }
protocol P { func p() }
protocol Q: AnyObject { func q() }
extension Int: P { func p() {} }
extension K: P, Q { func p() {}; func q() {} }
enum Err: Error { case e }
enum Tri { case x, y, z }
enum One { case only }
@objc enum ObjE: Int { case p, q }
struct Weak { weak var k: K? }
struct Unown { unowned let k: K }
struct Unman { unowned(unsafe) let k: K }
struct Fn { var f: () -> Void } // in a struct, so that generic code doesn't wrap the closure in a thunk
struct CFn { var f: @convention(c) () -> Void }
class Sub { }
final class SubQ: Sub, Q { func q() {} }
final class NSQ: NSObject, Q { func q() {} }
final class GC<T: AnyObject> { var x: T; init(_ x: T) { self.x = x } }
struct Block { var f: @convention(block) () -> Void }
struct Mirror1 { var a: K; var b: K??; }
struct Big { var a = 1, b = 2, c = 3, d = 4 }
struct Phantom<T> { var x: Int }
struct Pack<each T> { var content: (repeat each T) }
struct G2<A, B> { var a: A; var b: B }
enum GE<A, B> { case a(A), b(B), c, d }

let k1 = K(), k2 = K(), l1 = L(), d1 = D(), o1 = NSObject(), ns1 = NSMutableString(string: "a long enough string to be an object")
let arr = [1, 2, 3].map { $0 * (CommandLine.arguments.count > 0 ? 3 : 0) }, dict = ["a": arr[0]]
func nothing() {}
let fn: () -> Void = nothing
let cfn: @convention(c) () -> Void = { }
let px: any P = 5, pk: any P = K(), qk: any Q = K(), err: any Error = Err.e
let anyT: Any.Type = String.self, kT: K.Type = K.self, pT: (any P).Type = (any P).self
let anyInt: Any = 5, anyKKnil: Any = K??.none as Any, anyKKsome: Any = K??.some(.some(k1)) as Any, anyBig: Any = Big()
let metaP: any P.Type = K.self, cfs = "a string kept as an object" as CFString, subQ: any Sub & Q = SubQ(), nsQ: any NSObject & Q = NSQ(), blk: @convention(block) () -> Void = { _ = k1 }
let uuid = UUID(uuidString: "01020304-0506-0708-090A-0B0C0D0E0F10")!, set1: Set<Int> = [arr[0]], gck = GC(k1)
let raw = UnsafeRawPointer(bitPattern: 0x7000_1234_5678)!
let weakBox = Weak(k: k1), unownBox = Unown(k: k1), unmanBox = Unman(k: k1), rect = CGRect(x: 1, y: 2, width: 3, height: 4)
let boxInt = Box(5), boxKK = Box<K??>(nil)

var names: [UInt64: String] = [:], addrs: [String: UInt64] = [:]
let low: UInt64 = 0x00ff_ffff_ffff_fff8
func know(_ n: String, _ w: UInt64) { if w > 0xffff_ffff, names[w] == nil { names[w] = n; addrs[n] = w } }
func know<T>(_ n: String, _ v: T) {
    withUnsafeBytes(of: v) { b in for i in 0 ..< b.count / 8 { know("\(n).\(i)", b.loadUnaligned(fromByteOffset: 8 * i, as: UInt64.self)) } }
}
func knowAll() {
    know("k1", k1); know("k2", k2); know("l1", l1); know("d1", d1); know("o1", o1); know("ns1", ns1); know("arr", arr); know("dict", dict)
    know("nothing", Fn(f: nothing)); know("fn", fn); know("cfn", cfn); know("px", px); know("pk", pk); know("qk", qk); know("err", err); know("anyT", anyT); know("kT", kT)
    know("pT", pT); know("anyInt", anyInt); know("anyKK", anyKKnil); know("anyKKs", anyKKsome); know("anyBig", anyBig)
    know("weak", weakBox); know("boxInt", boxInt); know("boxKK", boxKK); know("metaP", metaP); know("cfs", cfs); know("subQ", subQ); know("nsQ", nsQ); know("blk", blk); know("set1", set1); know("gck", gck); know("empty", [Int]())
}
func text(_ b: UnsafeRawBufferPointer) -> String {
    var o: [String] = []
    for i in stride(from: 0, to: b.count, by: 8) {
        var w: UInt64 = 0
        withUnsafeMutableBytes(of: &w) { d in for j in i ..< min(i + 8, b.count) { d[j - i] = b[j] } }
        if let n = names[w] { o.append("@\(n)^0") }
        else if w > 0xffff_ffff, let n = names[w & low] { o.append("@\(n)^" + String(w ^ (w & low), radix: 16)) }
        else { o.append(String(w, radix: 16)) }
    }
    return o.isEmpty ? "-" : o.joined(separator: ",")
}
func bytes(_ s: String, _ size: Int, _ look: (String) -> UInt64) -> [UInt8] {
    var o: [UInt8] = []
    if s != "-" { for p in s.split(separator: ",") {
        var w: UInt64
        if p.first == "@" { let q = p.dropFirst().split(separator: "^"); w = look(String(q[0])) ^ UInt64(q[1], radix: 16)! } else { w = UInt64(p, radix: 16)! }
        withUnsafeBytes(of: &w) { o.append(contentsOf: $0) }
    } }
    return Array(o.prefix(size))
}
func tree(_ t: Any.Type) -> String {
    var b = [CChar](repeating: 0, count: 1 << 16)
    swl_test_print(unsafeBitCast(t, to: UnsafeRawPointer.self), &b, b.count)
    return String(cString: b)
}
func convert(_ t: Any.Type, _ v: [UInt8], _ from: Int32, _ to: Int32) -> (Int32, Int32, [UInt8]) {
    var r: Int32 = 0, why: Int32 = 0
    let p = UnsafeMutableRawPointer.allocate(byteCount: v.count + 64, alignment: 16)
    defer { p.deallocate() }
    v.withUnsafeBytes { if v.count > 0 { p.copyMemory(from: $0.baseAddress!, byteCount: v.count) } }
    p.storeBytes(of: 0x5a5a5a5a5a5a5a5a, toByteOffset: v.count + 8 & ~7, as: UInt64.self)
    swl_test_convert(unsafeBitCast(t, to: UnsafeRawPointer.self), p, from, to, &r, &why)
    if p.load(fromByteOffset: v.count + 8 & ~7, as: UInt64.self) != 0x5a5a5a5a5a5a5a5a { print("OVERRUN", t) }
    return (r, why, Array(UnsafeRawBufferPointer(start: p, count: v.count)))
}

setbuf(stdout, nil)
swl_test_quiet()
let trace = getenv("SWL_TRACE") != nil
let mode = CommandLine.arguments[1]
var lines: [String] = [], other: [String: String] = [:], fixture: [String] = []
struct Tally { var same = Set<Int>(), conv = Set<Int>(), refused: [Int: Int32] = [:], vsame = 0, vconv = 0, vkept = 0, vrefused = 0, exact = 0, bad = 0, differ = Set<Int>(), badShapes = Set<Int>() }
var T = Tally(), lastTree = -1
let ARM: Int32 = 0, X86: Int32 = 1

// Padding and unused buffers hold whatever was on the stack, so they can't be compared. The converter says which bytes
// it takes for meaningless; that claim is checked by letting native code read the result (Mirror, through the runtime's
// own witnesses): what it sees must be the original value.
func see<V>(_ b: [UInt8], _: V.Type) -> String {
    let m = UnsafeMutableRawPointer.allocate(byteCount: b.count + 16, alignment: 16)
    b.withUnsafeBytes { if b.count > 0 { m.copyMemory(from: $0.baseAddress!, byteCount: b.count) } }
    var s = ""
    dump(m.assumingMemoryBound(to: V.self).pointee, to: &s)
    return s
}

func shape<V>(_ n: Int, _ j: Int, _ put: (UnsafeMutablePointer<V>) -> Void) {
    let size = MemoryLayout<V>.size, m = UnsafeMutableRawPointer.allocate(byteCount: size + 16, alignment: 16)
    m.initializeMemory(as: UInt8.self, repeating: 0, count: size + 16)
    put(m.bindMemory(to: V.self, capacity: 1))
    let x = Array(UnsafeRawBufferPointer(start: m, count: size)), mine = x.withUnsafeBytes(text), t = V.self as Any.Type
    let raw = { (b: [UInt8]) in b.isEmpty ? "-" : b.map { ($0 < 16 ? "0" : "") + String($0, radix: 16) }.joined() }
    if mode == "dump" { lines.append("\(n) \(j) \(size) \(mine) \(raw(x))"); return }
    #if LIVE
    // say: what native arm64 reads; live: what native x86_64 code reads in a translated program
    func plain(_ s: String) -> String { s.replacingOccurrences(of: "0x[0-9a-f]+|pointerValue: [0-9]+", with: "0x", options: .regularExpression).replacingOccurrences(of: "\n", with: "|") }
    if mode == "say" { lines.append("\(n) \(j) \(plain(seeNative(m, V.self)))"); return }
    if mode == "live" {
        guard let want = other["\(n) \(j)"] else { print("MISSING", n, j); return }
        if trace { fputs("\(n) \(j) \(t) \(mine)\n", stderr) }
        let ty = swl_type_of(swl_test_env(), unsafeBitCast(t, to: UnsafeRawPointer.self))
        if trace { fputs("tree \(tree(t))\n", stderr) }
        if swl_reason(ty) != 0 { T.refused[n] = swl_reason(ty); T.vrefused += 1; return }
        let c = UnsafeMutableRawPointer.allocate(byteCount: size + 16, alignment: 16)
        c.copyMemory(from: m, byteCount: size + 16)
        var r: Int32 = 0, why: Int32 = 0
        swl_test_convert(unsafeBitCast(t, to: UnsafeRawPointer.self), c, ARM, X86, &r, &why)
        // A read by the wrong rules may crash. The log says how far we got; live.sh starts us again after that value.
        for (what, p) in [("raw", m), (["same", "converted", "refused"][Int(r)], c)] where !logged.contains("\(n) \(j) \(what)") {
            note("\(n) \(j) \(what) crash\n")
            let got = plain(seeNative(p, V.self))
            note("\(n) \(j) \(what) \(got == want ? "right" : "misread")\n")
        }
        return
    }
    #endif
    guard let line = other["\(n) \(j)"] else { if mode == "check" { print("MISSING", n, j); T.bad += 1 }; return }
    let f = line.split(separator: " "); if trace { fputs("\(n) \(j) \(V.self) \(line)\n", stderr) }
    if mode == "verify" { // the x86_64 values, converted to our layout there: native arm64 code reads them
        T.vsame += 1
        let want = see(x, V.self), got = see(bytes(String(f[1]), size, { addrs[$0]! }), V.self)
        if want != got { T.bad += 1; print("BAD (read natively)", n, j, t, want, got) }
        return
    }
    let ty = swl_type_of(swl_test_env(), unsafeBitCast(t, to: UnsafeRawPointer.self)), why = swl_reason(ty)
    if Int(f[0])! != size { // the two layouts have different sizes: only a refusal is right
        T.differ.insert(n); T.refused[n] = why; T.vrefused += 1
        if why != 4 { print("SIZE", n, t, f[0], size, tree(t)); T.bad += 1 }
        return
    }
    var a = bytes(String(f[1]), size, { addrs[$0]! })
    var da = [UInt8](repeating: 0, count: size + 1), dx = da
    swl_defined(swl_test_env(), ty, x, X86, &dx)
    // A word is a pointer only if all of it is defined. A tag next to padding that still holds an old pointer isn't one:
    // it keeps the bytes it had, not the address its name has here.
    let was = Array(f[2].utf8)
    for w in stride(from: 0, to: size, by: 8) where dx[w ..< min(w + 8, size)].contains(where: { $0 != 0xff }) {
        for i in w ..< min(w + 8, size) { a[i] = UInt8(String(decoding: was[2 * i ..< 2 * i + 2], as: UTF8.self), radix: 16)! }
    }
    let arm = a.withUnsafeBytes(text)
    swl_defined(swl_test_env(), ty, a, ARM, &da)
    let equal = { (p: [UInt8], q: [UInt8], d: [UInt8]) in !(0 ..< size).contains { (p[$0] ^ q[$0]) & d[$0] != 0 } }
    let differ = !equal(a, x, da) || !equal(a, x, dx)
    if differ { T.differ.insert(n) }
    let (r, _, got) = convert(t, a, ARM, X86), (r2, _, back) = convert(t, x, X86, ARM)
    if why != 0 { T.refused[n] = why; T.vrefused += 1; if got != a || back != x { print("TOUCHED", n); T.bad += 1 }; return }
    if r == 2 || r2 == 2 { // a value we can't rewrite (an Any with a box)
        T.refused[n] = 100; T.vrefused += 1
        if r != r2 || got != a { print("HALF", n, j, t, r, r2, tree(t), arm, mine); T.bad += 1 }
        return
    }
    var ok = equal(got, x, dx) && equal(back, a, da)
    if got == x { T.exact += 1 }
    if ok { let want = see(x, V.self); if trace { fputs("own value read\nx \(x.withUnsafeBytes(text))\ng \(got.withUnsafeBytes(text))\nd \(da.withUnsafeBytes(text))\nd \(dx.withUnsafeBytes(text)) \(tree(t))\n\(want)", stderr) }; let have = see(got, V.self); if want != have { ok = false; print("READ", want, have) } }
    if !ok {
        T.bad += 1
        if T.badShapes.insert(n).inserted { print("BAD", n, j, t, "\n  tree", tree(t), "\n  arm ", arm, "\n  x86 ", mine, "\n  a>x ", got.withUnsafeBytes(text), "\n  x>a ", back.withUnsafeBytes(text)) }
    }
    let clean = { (b: [UInt8], d: [UInt8]) in (0 ..< size).map { b[$0] & d[$0] }.withUnsafeBytes(text) }
    lines.append("\(n) \(j) \(size) \(clean(back, da))")
    if r == 0 { T.same.insert(n); T.vsame += 1 } else { T.conv.insert(n); if !differ { T.vkept += 1 } else { T.vconv += 1 } }
    if lastTree != n { lastTree = n; fixture.append("T \(tree(t))") }
    fixture.append("V \(size) \(clean(a, da)) \(clean(x, dx))")
}

knowAll()
var logged = Set<String>(), log: UnsafeMutablePointer<FILE>?
func note(_ s: String) { fputs(s, log); fflush(log) }
if mode == "live" {
    swl_test_live(CommandLine.arguments[3] == "wrapped" ? 1 : 0)
    for l in ((try? String(contentsOfFile: CommandLine.arguments[4], encoding: .utf8)) ?? "").split(separator: "\n") { logged.insert(l.split(separator: " ").prefix(3).joined(separator: " ")) }
    log = fopen(CommandLine.arguments[4], "a")
}
if mode == "dump" || mode == "say" {
    allShapes()
    try! lines.joined(separator: "\n").write(toFile: CommandLine.arguments[2], atomically: true, encoding: .utf8)
    print("dumped", lines.count)
} else {
    for l in try! String(contentsOfFile: CommandLine.arguments[2], encoding: .utf8).split(separator: "\n") {
        let f = l.split(separator: " ", maxSplits: 2)
        other["\(f[0]) \(f[1])"] = String(f[2])
    }
    allShapes()
    if mode == "live" {
        print("refused types by reason:", Dictionary(grouping: T.refused.values, by: { $0 }).mapValues(\.count))
        exit(0)
    }
    if mode == "verify" { print("read by native arm64 code: \(T.vsame) values, WRONG \(T.bad)"); exit(T.bad == 0 ? 0 : 1) }
    try! lines.joined(separator: "\n").write(toFile: CommandLine.arguments[2] + ".back", atomically: true, encoding: .utf8)
    let same = T.same.subtracting(T.conv).subtracting(T.refused.keys), conv = T.conv.subtracting(T.refused.keys)
    print("shapes: agree \(same.count), convert \(conv.count), refused \(T.refused.count); shapes whose bytes differ between the two: \(T.differ.count)")
    print("values: agree \(T.vsame), rewritten \(T.vconv), checked and kept \(T.vkept), refused \(T.vrefused), WRONG \(T.bad); equal including undefined bytes \(T.exact)")
    print("refused by reason:", Dictionary(grouping: T.refused.values, by: { $0 }).mapValues(\.count))
    print("differ and refused:", T.differ.intersection(T.refused.keys).count)
    for (n, w) in T.refused.sorted(by: { $0.key < $1.key }).filter({ $0.value != 4 }).prefix(30) { print("  refused", n, "reason", w) }
    if CommandLine.arguments.count > 3 {
        var at = Dictionary(uniqueKeysWithValues: addrs.keys.sorted().enumerated().map { ($1, UInt64(0x6000_0000_0000) + UInt64($0) << 12) })
        for (n, w) in addrs where w & 7 != 0 || w & ~low != 0 { at[n]! |= w & ~low } // a word with tag bits of its own
        let fake = { (s: String, size: Int) in bytes(s, size, { at[$0]! }).map { ($0 < 16 ? "0" : "") + String($0, radix: 16) }.joined() }
        var o = ["# recorded by tests/swift_layout (oracle.sh): T tree, V arm64 bytes, x86_64 bytes; D: a metadata word, is the value boxed, its type"]
        for (n, t) in [("anyInt.3", Int.self as Any.Type), ("anyKK.3", K??.self), ("px.3", Int.self), ("pk.3", K.self), ("anyBig.3", Big.self)] where at[n] != nil { o.append("D \(String(at[n]!, radix: 16)) \(t == Big.self ? 1 : 0) \(tree(t))") }
        for l in fixture {
            let f = l.split(separator: " ")
            o.append(f[0] == "V" ? "V \(f[1] == "0" ? "-" : fake(String(f[2]), Int(f[1])!)) \(f[1] == "0" ? "-" : fake(String(f[3]), Int(f[1])!))" : l)
        }
        try! (o.joined(separator: "\n") + "\n").write(toFile: CommandLine.arguments[3], atomically: true, encoding: .utf8)
    }
    exit(T.bad == 0 ? 0 : 1)
}
