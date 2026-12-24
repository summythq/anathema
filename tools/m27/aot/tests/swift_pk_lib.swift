// Universal helper for swift_pk_test.swift: a Swift function whose arm64 stack arguments are packed.
// Build per arch (arm64, x86_64): swiftc -O -target <arch>-apple-macos14 -emit-library -module-name PK
//   -emit-module -emit-module-path <arch>/PK.swiftmodule tests/swift_pk_lib.swift -o libPK.<arch>.dylib
//   -Xlinker -install_name -Xlinker @rpath/libPK.dylib; then lipo them into libPK.dylib.
// gen_swiftpk.py <names> PK=libPK.dylib derives (2,0,1) (3,2,2) (4,4,1) (5,8,4) (6,16,8) (7,24,8) (8,32,1).
import Darwin
public func pkcall(_ a: Int, _ b: Int, _ c: Int, _ d: Int, _ e: Int, _ f: Int, _ g: Int, _ h: Int,
                   _ x: Bool, _ y: Int16, _ z: UInt8, _ w: Int32, _ s: String, _ q: Bool, _ r: Float) -> String {
    setbuf(stdout, nil); print("ints", a, b, c, d, e, f, g, h)
    print("narrow", x, y, z, w)
    print("s.utf8.count", s.utf8.count)
    print("q r", q, r)
    return "\(a) \(b) \(c) \(d) \(e) \(f) \(g) \(h) \(x) \(y) \(z) \(w) \(s) \(q) \(r)"
}

// A String in x0/x1 and a String? on the stack behind two packed Bools. The callee copies the one on the stack into its
// first field with a single 16-byte load on x86_64 (movaps), which gen_swiftpk.py once counted as 8 bytes: the second
// word then came from the wrong arm64 stack word.
public struct PKRow {
    public let name: String?
    public let title: String
    public let x: Bool, y: Bool, z: Bool
    public init(_ title: String, _ a: Int, _ b: Int, _ c: Int, _ d: Int, _ e: Int, _ f: Int,
                _ x: Bool, _ y: Bool, _ name: String?, _ z: Bool) {
        self.name = name
        self.title = title
        self.x = x
        self.y = y
        self.z = z
    }
}
