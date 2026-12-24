// difftest: flags="-O -parse-as-library" sdkmin=15 lib=swift_nil_args_lib.swift:libNilArgs.dylib
// Data? among arguments that fill every integer and floating-point register, with self, an error and an async context.
import Foundation
import NilArgs

@inline(never) func same<T>(_ v: T) -> T { v }
@main struct Main {
    static func main() async {
        setvbuf(stdout, nil, _IOLBF, 0)
        let none: Data? = same(nil), some: Data? = same(Data([9, 8])), long: Data? = same(Data(repeating: 1, count: 40)), b = Box(same(5))
        for d in [none, some, none] { print(full(same(1), 2, d, 3, 4, 5, 6, 1.5, 2.5, 3.5, 4.5, 5.5, 6.5, 7.5, same(8.5))) }
        for (a, k, d) in [(1, 2, none), (1, 0, none), (3, 4, some), (3, 4, long), (-1, 4, none)] {
            do { print("box", try b.full(same(a), k, d, 3, 4, 5, 6, 7.5, 8.5).map { [UInt8]($0) } ?? []) } catch { print("box threw", error) }
            do { print("later", try await b.later(d, same(a), some, 2.5), try await b.later(d, same(a), none, 3.5)) } catch { print("later threw", error) }
        }
    }
}
