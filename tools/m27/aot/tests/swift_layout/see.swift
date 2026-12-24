// Native side of live.sh: reads a value through its metadata, as AttributeGraph and SwiftUI's generic code do.
public func seeNative<T>(_ p: UnsafeRawPointer, _: T.Type) -> String {
    var s = ""
    dump(p.assumingMemoryBound(to: T.self).pointee, to: &s)
    return s
}
// a native library calling the program's witnesses, as SwiftUI calls View.body and ==
public func equalNative<T: Equatable>(_ p: UnsafeRawPointer, _ q: UnsafeRawPointer, _: T.Type) -> Bool {
    p.assumingMemoryBound(to: T.self).pointee == q.assumingMemoryBound(to: T.self).pointee
}
public func idNative<T: Identifiable>(_ p: UnsafeRawPointer, _: T.Type) -> String {
    let id = p.assumingMemoryBound(to: T.self).pointee.id
    return withUnsafePointer(to: id) { seeNative($0, T.ID.self) }
}
public func lastNative<T>(_ p: UnsafeRawPointer, _: T.Type) -> String { // through an Array of native making
    var a = [T](repeating: p.assumingMemoryBound(to: T.self).pointee, count: 3)
    a.append(p.assumingMemoryBound(to: T.self).pointee); a.remove(at: 1)
    let o: T?? = a.popLast()
    return a.withUnsafeBytes { seeNative($0.baseAddress! + MemoryLayout<T>.stride, T.self) } + (o == nil ? "none" : "some")
}
