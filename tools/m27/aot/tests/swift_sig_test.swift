// Calls swift_sig_lib.swift's functions. The output of the arm64 program run on an Apple silicon Mac and of the translated
// one has to be the same: tests/swift_sig_test.expected.
import CoreGraphics
import Foundation
import PS

struct E1: Error { var code = 7 }
@inline(never) func opaque<T>(_ x: T) -> T { x }

// Apple's own: uuid_t is a tuple of 16 bytes, each an argument, eight of them in one arm stack word
@inline(never) func uuid(_ n: UInt8) -> UUID {
    UUID(uuid: (n, 1, 2, 3, 4, 5, 6, 7, 8, n &+ 9, 10, 11, 12, 13, 14, n &+ 15))
}
setvbuf(stdout, nil, _IONBF, 0)
for i in 0..<3 {
    print(uuid(UInt8(opaque(i) * 16)))
    let t = opaque(i) != 1, n = opaque(i * 1000 - 7), s = opaque("s\(i)")
    bools(s, "two", "a string longer than fifteen bytes \(n)", t, !t, t, !t, t)
    bar(conn: UInt32(i + 9), space: 5, display: s, theme: t ? .dark : .other, full: t, active: !t, rects: [.zero], logo: 24.5,
        window: UInt32(50 + i), revealed: t, duration: 0.25, hidden: !t, user: t, rtl: i == 2 ? nil : !t)
    optionals(1, 2, 3, 4, 5, 6, 7, n, t ? n : nil, i == 0 ? nil : t, t ? 1.5 : nil, t ? Int32(n) : nil, t ? s : nil, t ? nil : 200,
              t ? CGPoint(x: n, y: 2) : nil, t ? nil : CGRect(x: 1, y: 2, width: 3, height: 4), Int16(n))
    floats(1, 2, 3, 4, 5, 6, 7, Double(n), Float(n) / 2, 9.5, n, 11, CGRect(x: 1, y: n, width: 3, height: 4))
    own(1, 2, n, Pair(a: Int32(n), b: t), Big(n), Three(i + 3), Pair(a: 5, b: !t), t, UInt16(i + 700), Int32(n), s, !t)
    let o = Obj(s)
    protocols(1, 2, 3, 4, 5, n, o, o, t, Int32(n), n, !t, E1(code: n))
    generic(s, "b", "c", n, s, t, Int16(n), n + 1, "u")
    closures(s, "b", n, t, { $0 + n }, !t, { t }, UInt32(i), Date(timeIntervalSince1970: Double(i)), Data(count: i), t)
    var flag = t
    let r = many(n, (Int32(n), t, 2.5), 0..<(i + 4), 1.5...Double(i + 2), "hello"[...], [1, 2, 3][1...], t, .seconds(i), Int8(i), &flag, Bool.self, !t)
    print(r, flag)
    CGRect(x: 1, y: 2, width: n, height: 4).method(s, "b", "c", t, !t, t, !t)
    print("request", Request(loggingIdentifier: s, clientData: Big(n), uuid: uuid(9), sessionID: Session(s), requiredAssetIDs: t ? [s] : nil,
        excludedResourceTypes: t ? nil : [s, "x"], isInference: t, isStream: !t, isInputStream: t, subrequestID: UInt32(i + 70000),
        allInputStreamed: !t, useCaseID: "use case \(n)", reason: t ? nil : .dark, attempt: i, limit: n).text)
    print("event", Event(subsystem: s, session: uuid(3), step: t ? s : nil, invocation: t ? nil : uuid(4), client: uuid(5), request: nil, errors: [s],
        useCase: s, additional: [.dark], requestor: "r", onBehalfOf: t ? "o" : nil, provider: "p", priority: t ? .other : nil, asset: s, assets: [i, n],
        metadata: Pair(a: Int32(n), b: t), context: t ? Big(n) : nil, timestamp: Date(timeIntervalSince1970: Double(i)),
        monotonic: Date(timeIntervalSince1970: Double(n))).text)
}
