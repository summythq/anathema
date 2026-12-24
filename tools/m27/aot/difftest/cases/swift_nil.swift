// difftest: flags="-O -parse-as-library" sdkmin=15
// "No value" of Swift types whose bits differ between arm64 and x86_64, handed to native functions and back.
import Combine
import Foundation

@inline(never) func same<T>(_ v: T) -> T { v }

// Data?: nil is 0xf000000000000000 in the second word on arm64, 0xff00000000000000 on x86_64
func bodies() {
    var r = URLRequest(url: URL(string: "http://localhost/")!)
    r.httpBody = same(Data([1, 2, 3]))
    print("body", r.httpBody.map { $0.count } ?? -1)
    r.httpBody = same(nil)
    print("no body", r.httpBody.map { $0.count } ?? -1, r.httpBody == nil)
    r.httpBody = same(Data(repeating: 7, count: 100))
    print("long body", r.httpBody.map { $0.count } ?? -1)
    print("base64", Data(base64Encoded: same("AQID")).map { $0.count } ?? -1, Data(base64Encoded: same("*")) == nil)
}

// the end of a sequence of Optional objects: nil of a T??, extra inhabitant 1 on arm64, 2 on x86_64
func sequences() async {
    var n = 0, nils = 0
    for await o in [NSNumber(value: 5), nil, NSNumber(value: 7)].publisher.values { if let o { n += o.intValue } else { nils += 1 } }
    print("publisher", n, nils)
    n = 0; nils = 0
    let s = AsyncStream<NSNumber?> { c in c.yield(NSNumber(value: 3)); c.yield(nil); c.yield(NSNumber(value: 4)); c.finish() }
    for await o in s { if let o { n += o.intValue } else { nils += 1 } }
    print("stream", n, nils)
    n = 0; nils = 0
    for await o in s.map({ $0 }) { if let o { n += o.intValue } else { nils += 1 } }
    print("finished stream", n, nils)
    let strings = AsyncStream<String?> { c in c.yield("abc"); c.yield(nil); c.finish() }
    for await o in strings { print("string", o ?? "nil") }
    let datas = AsyncStream<Data?> { c in c.yield(Data([1])); c.yield(nil); c.finish() }
    for await d in datas { print("data", d.map { $0.count } ?? -1) }
    // types of the program: asking their witnesses runs translated code just before the call
    let pairs = AsyncStream<Pair<String>?> { c in c.yield(Pair(a: "x", b: [1], c: nil)); c.yield(nil); c.finish() }
    for await p in pairs { print("pair", p.map { $0.a + "\($0.b)" } ?? "nil") }
    let plain = AsyncStream<Pair<NSNumber>> { c in c.yield(Pair(a: 6, b: [], c: "z")); c.finish() }
    for await p in plain { print("plain pair", p.a, p.c ?? "nil") }
    print("pairs", each(AnySequence(same([NSNumber(value: 1), nil]))), count(repeatElement(same(Pair(a: 1.5, b: [2], c: "y")), count: 4)))
    let deep = AsyncStream<Deep<NSNumber?>> { c in c.yield(Deep(o: .some(nil), a: 3, n: 1)); c.yield(Deep(o: nil, a: nil, n: 2)); c.finish() }
    for await d in deep { print("deep", d.n, d.a ?? -1, d.o == nil) }
    await cold()
    let ints = AsyncStream<Int> { c in c.yield(1); c.finish() }
    for await i in ints { print("int", i) }
}

@inline(never) @_semantics("optimize.sil.specialize.generic.never")
func each<S: Sequence>(_ s: S) -> Int where S.Element == NSNumber? {
    var n = 0
    for o in s { n += o == nil ? 100 : 1; if n > 1000 { return -1 } }
    return n
}

func boxes() {
    // the iterator is libswiftCore's own code
    print("repeated", each(repeatElement(same(NSNumber(value: 1) as NSNumber?), count: 3)), each(repeatElement(same(nil), count: 2)))
    let it = same(AnyIterator(repeatElement(same(NSNumber(value: 1) as NSNumber?), count: 3).makeIterator()))
    var n = 0
    while let o = it.next() { n += o == nil ? 100 : 1; if n > 1000 { break } }
    print("any iterator", n)
    // the iterator is the program's
    print("program's", each(sequence(state: 0) { (i: inout Int) -> NSNumber?? in i += 1; return i > 3 ? .none : .some(i == 2 ? nil : 5) }))
    print("program's own", each(Own()), each(AnySequence(same(Own()))))
}
struct Pair<T: Sendable>: Sendable { let a: T, b: [Int], c: String? }
@inline(never) @_semantics("optimize.sil.specialize.generic.never")
func count<S: Sequence>(_ s: S) -> Int where S.Element == Pair<Double> { var n = 0; for p in s { n += p.b[0] }; return n }
struct Deep<T: Sendable>: Sendable { let o: NSNumber??, a: T, n: Int }
// The first call for a type looks its layout up. For the fields of the program's own types that runs the program's metadata
// functions, translated code, while the arguments of the call are already in the registers. Nothing may have copied a value
// of the type before (that looks it up too), so these sequences are empty.
struct Inner1: Sendable { let v: Int, s: String }
struct Inner2: Sendable { let v: Int, s: String }
struct Inner3: Sendable { let v: Int, s: String }
struct Outer1: Sendable { let i: Inner1, k: NSNumber? }
struct Outer2: Sendable { let i: Inner2, k: NSNumber? }
struct Outer3: Sendable { let i: Inner3, k: NSNumber? }
@inline(never) func cold() async {
    let guardWords = same([1, 2, 3, 4])
    var n = 0
    for await o in same(AsyncStream<Outer1?> { $0.finish() }) { n += o == nil ? 1 : 2 }
    print("cold stream", n)
    for await o in same(Empty<Outer2?, Never>()).values { n += o == nil ? 1 : 2 }
    print("cold publisher", n)
    print("cold sequence", ended(repeatElement(same(nil as Outer3?), count: same(0))), guardWords)
}
@inline(never) @_semantics("optimize.sil.specialize.generic.never")
func ended<S: Sequence>(_ s: S) -> Int where S.Element == Outer3? { var n = 0; for o in s { n += o == nil ? 1 : 2 }; return n }
struct Own: Sequence, IteratorProtocol {
    var i = 0
    mutating func next() -> NSNumber?? { i += 1; return i > 3 ? .none : .some(i == 2 ? nil : 5) }
}

@main struct Main {
    static func main() async {
        setvbuf(stdout, nil, _IOLBF, 0)
        bodies()
        boxes()
        await sequences()
        print("done")
    }
}
