// difftest: flags="-O -parse-as-library" sdkmin=15 lib=swift_optionals_lib.swift:libOptionals.dylib
// Every kind of Optional across the border, both ways: into native functions, out of plain, throwing and async ones.
import Foundation
import Optionals

@inline(never) func same<T>(_ v: T) -> T { v }
func k(_ v: K??) -> String { v.map { $0.map { "\($0.n)" } ?? "inner nil" } ?? "nil" }
func s(_ v: String??) -> String { v.map { $0 ?? "inner nil" } ?? "nil" }
func d(_ v: Data??) -> String { v.map { $0.map { "\($0.count)" } ?? "inner nil" } ?? "nil" }
func r(_ r: R?) -> String { switch r { case nil: return "nil"; case .a(let k)?: return "a\(k.n)"; case .b(let a)?: return "b\(a)"; case .c?: return "c"; case .d?: return "d" } }
@main struct Main {
    static func main() async {
        setvbuf(stdout, nil, _IOLBF, 0)
        let o = K(7)
        print("URL", seeURL(same(nil)), seeURL(same(URL(string: "http://b/"))))
        print("String", seeString(same(nil)), seeString(same("")), seeString(same("a longer string than fits")))
        print("String??", seeString2(same(.none)), seeString2(same(.some(nil))), seeString2(same("q")))
        print("Data", seeData(same(nil)), seeData(same(Data())), seeData(same(Data([1, 2]))), seeData(same(Data(repeating: 0, count: 99))))
        print("Data??", seeData2(same(.none)), seeData2(same(.some(nil))), seeData2(same(Data([1]))))
        print("class", seeK(same(nil)), seeK(same(o)), "??", seeK2(same(.none)), seeK2(same(.some(nil))), seeK2(same(o)))
        print("array??", seeArray2(same(.none)), seeArray2(same(.some(nil))), seeArray2(same([1])))
        print("any P", seeP(same(nil)), seeP(same(o)))
        print("any C", seeC(same(nil)), seeC(same(o)))
        print("Error", seeError(same(nil)), seeError(same(Bad.no)))
        print("numbers", seeInt(same(nil), same(nil), same(nil)), seeInt(same(3), same(true), same(1.5)), seeInt(same(0), same(false), same(0)))
        print("enum", seeE(same(nil)), seeE(same(.none1)), seeE(same(.none2)), seeE(same(.i(4))), seeE(same(.s("t"))))
        print("enum with objects", seeR(same(nil)), seeR(same(.a(o))), seeR(same(.b([1, 2]))), seeR(same(.c)), seeR(same(.d)))
        print("struct", seeS(same(nil)), seeS(same(S(o, 2))), "closure", seeF(same(nil)), seeF(same({ $0 * 2 })), "Date", seeDate(same(nil)), seeDate(same(Date(timeIntervalSince1970: 5))))
        for n in 0..<3 { print("back", n, giveURL(same(n))?.absoluteString ?? "nil", s(giveString2(same(n))), giveData(same(n)).map { $0.count } ?? -1, d(giveData2(same(n))), k(giveK2(same(n)))) }
        for n in 0..<5 { print("enum back", n, giveE(same(n)).map { "\($0)" } ?? "nil", say(giveR(same(n))), r(giveR(same(n)))) }
        for n in -1..<3 { do { print("throws", n, k(try tryK2(same(n))), k(try await laterK2(same(n)))) } catch { print("threw", n) }; do { print("async", n, k(try await laterK2(same(n)))) } catch { print("async threw", n) } }
        for n in 0..<3 { let (a, c, e) = await laterPair(same(n)); print("async", n, s(await laterString2(nil, same(n))), d(await laterData2(nil, same(n))), a, c.map { $0.count } ?? -1, e) }
        print("async round", s(await laterString2(same(.some(nil)), 9)), s(await laterString2(same(.none), 9)), d(await laterData2(same(.some(nil)), 9)), d(await laterData2(same(.none), 9)))
    }
}
