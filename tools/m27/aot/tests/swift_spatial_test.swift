// A program that links SpatialPreview, which no x86_64 macOS has (rt/aot_spatial.s stands in for it).
//   swiftc -O -target arm64-apple-macos14 -parse-as-library -enable-library-evolution -emit-library -emit-module
//     -module-name SpatialPreview tests/swift_spatial_lib.swift -o /tmp/sp/libSpatialPreview.dylib
//   swiftc -O -target arm64-apple-macos14 -parse-as-library -I /tmp/sp -L /tmp/sp
//     -Xlinker -weak-lSpatialPreview tests/swift_spatial_test.swift -o /tmp/sp/t
//   m27aot /tmp/sp/t -o /tmp/sp/t.x86; run it without the library there. Native: "available true" in every line that has
//   it, translated: false. The import is weak as importcheck makes it. Without
//   aot_spatial.s it calls 0.
import SpatialPreview

final class Window {
    var session: DocumentPreviewSession?
    var observer: ConnectedSpatialEndpointObserver?
    init() { observer = ConnectedSpatialEndpointObserver() }
}

@inline(never) func same(_ a: Any) -> Bool { a is ConnectedSpatialEndpointObserver }

@main struct T {
    static func main() {
        for _ in 0..<3 {
            let w = Window()
            print("available", w.observer!.isEndpointAvailable, "session", w.session == nil)
            weak let gone = w.observer
            let o: AnyObject = w.observer!
            print(type(of: o), same(o), same("x"), gone != nil)
        }
        let all = (0..<1000).map { _ in Window() }
        print(all.filter { $0.observer!.isEndpointAvailable }.count, Mirror(reflecting: all[0]).children.count)
        print(Set(all.map { ObjectIdentifier(type(of: $0.observer!)) }).count, DocumentPreviewSession.self)
    }
}
