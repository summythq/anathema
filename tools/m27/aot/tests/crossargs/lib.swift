import Foundation

public func probe(_ a: Int, _ b: Int, _ c: Int, _ d: Int, _ e: Int, _ f: Int, _ g: Int, _ h: Int,
                  _ i: Int, _ j: Int, _ k: Int, _ l: Int, _ m: Int, _ n: Int, _ o: Int, _ p: Int,
                  _ q: Int, _ r: Int, _ s: Int, _ t: Int, _ u: Int, _ v: Int, _ w: Int, _ x: Int,
                  _ y: Int, _ z: Int, _ aa: Int, _ bb: Int) {
    print([a, b, c, d, e, f, g, h, i, j, k, l, m, n, o, p, q, r, s, t, u, v, w, x, y, z, aa, bb])
}

public func dates(_ a: String, _ b: String?, _ d: Date?, _ e: Date?) {
    print(a, b as Any, d?.timeIntervalSince1970 as Any, e?.timeIntervalSince1970 as Any)
}
