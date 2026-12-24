// difftest: flags="-O -parse-as-library" sdkmin=15
// Closures of the program that answer "nothing" for a type that is an Optional itself, called by native generic code: the outer
// nil is extra inhabitant 1, a 1 in arm64's memory and a 2 in x86_64's. Native code asks the value witnesses about it.
import Combine
import Foundation

protocol Player { var name: String { get } }
protocol Remote { var far: Int { get } }
protocol Thing: AnyObject { var id: Int { get } }
struct Local: Player { var name: String }
struct Big: Player, Remote { var a = 1, b = 2, c = 3, d = 4; var name: String; var far = 9 }
final class Node: Thing { let id: Int; init(_ i: Int) { id = i } }
final class Unread { // the outer nil stands for "not made yet", and the program destroys it through the type's witnesses
    let name: String
    lazy var player: (any Player)? = Local(name: name)
    init(_ n: String) { name = n }
    deinit { print("gone", name) }
}
struct Holder<T> { var tag: Int; var value: T? }

// 1: a value, 2: an inner nil, 3: the outer nil
@inline(__always) func three<T>(_ i: Int, _ v: T) -> T?? { // specialised: the arm64 compiler writes the nils
    if i % 3 == 0 { return .none }
    return .some(i % 3 == 2 ? nil : v)
}
@inline(never) func pick<T>(_ i: Int, _ v: T) -> T?? { three(i, v) }

func kind<T>(_ v: T??) -> Int { // 1 a value, 10 an inner nil, 100 the outer nil
    guard let inner = v else { return 100 }
    return inner == nil ? 10 : 1
}

func through<T>(_ what: String, _ make: @escaping (Int) -> T??, _ show: @escaping (T) -> String) {
    var out: [String] = []
    let s = PassthroughSubject<Int, Never>()
    let c = s.compactMap(make).sink { out.append($0.map(show) ?? "nil") }
    for i in 1...7 { s.send(i) }
    c.cancel()
    print(what, out.joined(separator: " "))
}

@main struct Main {
    static func main() {
        through("protocol", { (i: Int) -> (any Player)?? in three(i, Local(name: "l\(i)")) }, { (v: any Player) -> String in v.name })
        through("boxed", { (i: Int) -> (any Player)?? in pick(i, Big(name: "b") as any Player) }, { (v: any Player) -> String in v.name })
        through("two protocols", { (i: Int) -> (any Player & Remote)?? in three(i, Big(name: "r\(i)")) }, { (v: any Player & Remote) -> String in "\(v.name)\(v.far)" })
        through("class protocol", { (i: Int) -> (any Thing)?? in three(i, Node(i)) }, { (v: any Thing) -> String in "\(v.id)" })
        through("any", { (i: Int) -> (Any)?? in three(i, i) }, { (v: Any) -> String in "\(v)" })
        through("error", { (i: Int) -> (any Error)?? in three(i, CocoaError(.fileNoSuchFile)) }, { (v: any Error) -> String in "\((v as NSError).code)" })
        through("object", { (i: Int) -> (AnyObject)?? in three(i, NSNumber(value: i)) }, { (v: AnyObject) -> String in "\(v)" })
        through("own class", { (i: Int) -> (Node)?? in three(i, Node(i)) }, { (v: Node) -> String in "\(v.id)" })
        through("system class", { (i: Int) -> (NSNumber)?? in three(i, NSNumber(value: i)) }, { (v: NSNumber) -> String in "\(v)" })
        through("string", { (i: Int) -> (String)?? in three(i, "a string that is not small \(i)") }, { (v: String) -> String in v })
        through("array", { (i: Int) -> ([Int])?? in three(i, [i]) }, { (v: [Int]) -> String in "\(v)" })
        through("dictionary", { (i: Int) -> ([String: Int])?? in three(i, ["k": i]) }, { (v: [String: Int]) -> String in "\(v)" })
        through("set", { (i: Int) -> (Set<Int>)?? in three(i, [i]) }, { (v: Set<Int>) -> String in "\(v)" })
        // the value inside a struct that native code only knows as a type argument
        let s = PassthroughSubject<Int, Never>()
        var n = 0
        let c = s.map { i in Holder<(any Player)?>(tag: i, value: pick(i, Local(name: "h") as any Player)) }
            .filter { $0.tag != 5 }.sink { h in n += kind(h.value) }
        for i in 1...6 { s.send(i) }
        c.cancel()
        print("holder", n)
        for i in 1...2 { let u = Unread("u\(i)"); if i == 2 { print(u.player?.name ?? "nil") } }
        // an array of them, destroyed and copied by the runtime
        var all: [(any Player)??] = []
        for i in 1...6 { all.append(pick(i, Local(name: "x\(i)") as any Player)) }
        let copy = all
        all.append(contentsOf: copy)
        all.removeFirst(2)
        var kinds: [Int] = []
        for v in all { kinds.append(kind(v)) }
        print("array of", kinds)
    }
}
