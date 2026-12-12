// Register-argument reference counting of libswiftCore: swift_retain_xN, swift_release_xN, swift_bridgeObjectRetain_xN
// and swift_bridgeObjectRelease_xN (x1-x15, x19-x28) are the plain functions with the object in xN. No x86_64
// libswiftCore has them; m27aot used to leave their binds NULL. Every line must match the native run. Build and run:
//   clang -target arm64-apple-macos14 -O2 -c tests/regarg_swift_regs.c -o /tmp/rsr.o
//   swiftc -O -target arm64-apple-macos14 tests/regarg_swift_test.swift /tmp/rsr.o -o /tmp/rst
//   m27aot /tmp/rst -o /tmp/rst.x86 --work /tmp/rst.work; arch -x86_64 /tmp/rst.x86 > /tmp/rst.out86; /tmp/rst > /tmp/rst.out; cmp /tmp/rst.out /tmp/rst.out86
// The translated binary must not import any `_xN` name: python3 tools/m27/importcheck.py check /tmp/rst.x86 (0 imports)
import Darwin

typealias P = UnsafeMutableRawPointer
@_silgen_name("swift_retainCount") func retainCount(_ p: P) -> UInt

@_silgen_name("t_swift_retain_x1") func sr_x1(_ p: P) -> P
@_silgen_name("t_swift_retain_x8") func sr_x8(_ p: P) -> P
@_silgen_name("t_swift_retain_x15") func sr_x15(_ p: P) -> P
@_silgen_name("t_swift_retain_x19") func sr_x19(_ p: P) -> P
@_silgen_name("t_swift_retain_x28") func sr_x28(_ p: P) -> P
@_silgen_name("t_swift_release_x1") func sl_x1(_ p: P)
@_silgen_name("t_swift_release_x8") func sl_x8(_ p: P)
@_silgen_name("t_swift_release_x15") func sl_x15(_ p: P)
@_silgen_name("t_swift_release_x19") func sl_x19(_ p: P)
@_silgen_name("t_swift_release_x28") func sl_x28(_ p: P)
@_silgen_name("t_swift_bridgeObjectRetain_x2") func br_x2(_ p: P) -> P
@_silgen_name("t_swift_bridgeObjectRetain_x9") func br_x9(_ p: P) -> P
@_silgen_name("t_swift_bridgeObjectRetain_x22") func br_x22(_ p: P) -> P
@_silgen_name("t_swift_bridgeObjectRelease_x2") func bl_x2(_ p: P)
@_silgen_name("t_swift_bridgeObjectRelease_x9") func bl_x9(_ p: P)
@_silgen_name("t_swift_bridgeObjectRelease_x22") func bl_x22(_ p: P)

var deinits = 0
final class Probe { deinit { deinits += 1 } }

setbuf(stdout, nil)
let p = Unmanaged.passRetained(Probe()).toOpaque()
print("start rc", retainCount(p))

let retains: [(String, (P) -> P, (P) -> Void)] = [
    ("x1", sr_x1, sl_x1), ("x8", sr_x8, sl_x8), ("x15", sr_x15, sl_x15), ("x19", sr_x19, sl_x19), ("x28", sr_x28, sl_x28),
]
for (n, retain, release) in retains {
    let r = retain(p)
    print("swift_retain_\(n) same", r == p, "rc", retainCount(p))
    release(p)
    print("swift_release_\(n) rc", retainCount(p), "deinits", deinits)
}
let bridges: [(String, (P) -> P, (P) -> Void)] = [("x2", br_x2, bl_x2), ("x9", br_x9, bl_x9), ("x22", br_x22, bl_x22)]
for (n, retain, release) in bridges {
    let r = retain(p)
    print("bridgeObjectRetain_\(n) same", r == p, "rc", retainCount(p))
    release(p)
    print("bridgeObjectRelease_\(n) rc", retainCount(p), "deinits", deinits)
}
// retained through one register, released through another
_ = sr_x8(p)
_ = br_x22(p)
print("two more rc", retainCount(p))
sl_x28(p)
bl_x2(p)
print("back rc", retainCount(p), "deinits", deinits)
// the last release deallocates
sl_x19(p)
print("deinits", deinits)
