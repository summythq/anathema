// The native side of swift_optionals.swift: every kind of Optional goes in and comes back, plainly, from a throwing and from an async function. Not in it, because they are still wrong (KNOWN-ISSUES E11) and no program of
// 26C62 calls such a function by name: `(any P)??`, and a `T??` in a result of more than four words.
import Foundation
public final class K { public let n: Int; public init(_ n: Int) { self.n = n } }
public protocol P { var id: Int { get } }
extension K: P { public var id: Int { n } }
public protocol C: AnyObject { var id: Int { get } }
extension K: C {}
public enum Bad: Error { case no }
@frozen public enum E: Equatable { case none1, none2, i(Int), s(String) }
@frozen public enum R { case a(K), b([Int]), c, d }
@frozen public struct S { public var k: K; public var n: Int; public init(_ k: K, _ n: Int) { self.k = k; self.n = n } }
public func say(_ e: E?) -> String { e.map { "\($0)" } ?? "nil" }
public func say(_ r: R?) -> String { switch r { case nil: return "nil"; case .a(let k)?: return "a\(k.n)"; case .b(let a)?: return "b\(a)"; case .c?: return "c"; case .d?: return "d" } }

// one set of functions a type: what native code sees, what it gives back
@inline(never) public func seeURL(_ v: URL?) -> String { v?.absoluteString ?? "nil" }
@inline(never) public func seeString(_ v: String?) -> String { v ?? "nil" }
@inline(never) public func seeString2(_ v: String??) -> String { v.map { $0 ?? "inner nil" } ?? "nil" }
@inline(never) public func seeData(_ v: Data?) -> String { v.map { "\($0.count)" } ?? "nil" }
@inline(never) public func seeData2(_ v: Data??) -> String { v.map { $0.map { "\($0.count)" } ?? "inner nil" } ?? "nil" }
@inline(never) public func seeK(_ v: K?) -> String { v.map { "\($0.n)" } ?? "nil" }
@inline(never) public func seeK2(_ v: K??) -> String { v.map { $0.map { "\($0.n)" } ?? "inner nil" } ?? "nil" }
@inline(never) public func seeArray2(_ v: [Int]??) -> String { v.map { $0.map { "\($0)" } ?? "inner nil" } ?? "nil" }
@inline(never) public func seeP(_ v: (any P)?) -> String { v.map { "\($0.id)" } ?? "nil" }
@inline(never) public func seeC(_ v: (any C)?) -> String { v.map { "\($0.id)" } ?? "nil" }
@inline(never) public func seeError(_ v: (any Error)?) -> String { v.map { "\($0)" } ?? "nil" }
@inline(never) public func seeInt(_ v: Int?, _ b: Bool?, _ d: Double?) -> String { "\(v ?? -1) \(b.map { "\($0)" } ?? "nil") \(d ?? -1)" }
@inline(never) public func seeE(_ v: E?) -> String { say(v) }
@inline(never) public func seeR(_ v: R?) -> String { say(v) }
@inline(never) public func seeS(_ v: S?) -> String { v.map { "\($0.k.n) \($0.n)" } ?? "nil" }
@inline(never) public func seeF(_ v: ((Int) -> Int)?) -> String { v.map { "\($0(3))" } ?? "nil" }
@inline(never) public func seeDate(_ v: Date?) -> String { v.map { "\($0.timeIntervalSince1970)" } ?? "nil" }

@inline(never) public func giveURL(_ n: Int) -> URL? { n == 0 ? nil : URL(string: "http://a/\(n)") }
@inline(never) public func giveString2(_ n: Int) -> String?? { if n == 0 { return .none }; if n == 1 { return Optional<String?>.some(nil) }; return .some(.some("s\(n)")) }
@inline(never) public func giveData(_ n: Int) -> Data? { n == 0 ? nil : Data(repeating: 1, count: n * 20) }
@inline(never) public func giveData2(_ n: Int) -> Data?? { if n == 0 { return .none }; if n == 1 { return Optional<Data?>.some(nil) }; return .some(.some(Data(repeating: 1, count: n * 20))) }
@inline(never) public func giveK2(_ n: Int) -> K?? { if n == 0 { return .none }; if n == 1 { return Optional<K?>.some(nil) }; return .some(.some(K(n))) }
@inline(never) public func giveE(_ n: Int) -> E? { n == 0 ? nil : n == 1 ? .none1 : n == 2 ? .none2 : n == 3 ? .i(5) : .s("x") }
@inline(never) public func giveR(_ n: Int) -> R? { n == 0 ? nil : n == 1 ? .c : n == 2 ? .d : n == 3 ? .a(K(3)) : .b([4]) }
@inline(never) public func tryK2(_ n: Int) throws -> K?? { if n < 0 { throw Bad.no }; return giveK2(n) }
@inline(never) public func laterK2(_ n: Int) async throws -> K?? { await Task.yield(); if n < 0 { throw Bad.no }; return giveK2(n) }
@inline(never) public func laterString2(_ v: String??, _ n: Int) async -> String?? { await Task.yield(); return n == 9 ? v : giveString2(n) }
@inline(never) public func laterData2(_ v: Data??, _ n: Int) async -> Data?? { await Task.yield(); return n == 9 ? v : giveData2(n) }
@inline(never) public func laterPair(_ n: Int) async -> (Double, Data?, Int) { await Task.yield(); return (Double(n) + 0.5, giveData(n), n) }
