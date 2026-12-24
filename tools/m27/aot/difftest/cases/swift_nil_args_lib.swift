// The native side of swift_nil_args.swift.
import Foundation
public enum Bad: Error { case no(Int) }
@inline(never) public func full(_ a: Int, _ b: Int, _ d: Data?, _ e: Int, _ f: Int, _ g: Int, _ h: Int, _ m: Double, _ n: Double, _ o: Double, _ p: Double,
                                _ q: Double, _ r: Double, _ s: Double, _ t: Double) -> String {
    "\(a) \(b) \(d.map { "\([UInt8]($0))" } ?? "nil") \(e) \(f) \(g) \(h) \([m, n, o, p, q, r, s, t])"
}
public final class Box {
    let n: Int
    public init(_ n: Int) { self.n = n }
    @inline(never) public final func full(_ a: Int, _ b: Int, _ d: Data?, _ e: Int, _ f: Int, _ g: Int, _ h: Int, _ m: Double, _ t: Float) throws -> Data? {
        if a < 0 { throw Bad.no(n) }
        guard let d else { return b == 0 ? nil : Data([UInt8(n), UInt8(a), UInt8(b), UInt8(e), UInt8(f), UInt8(g), UInt8(h), UInt8(m), UInt8(t)]) }
        return d + Data([UInt8(n), UInt8(h)])
    }
    @inline(never) public final func later(_ d: Data?, _ a: Int, _ e: Data?, _ m: Double) async throws -> Int {
        await Task.yield()
        if a < 0 { throw Bad.no(n) }
        return n * 1000 + (d?.count ?? 100) * 10 + (e?.count ?? 7) + a + Int(m)
    }
}
