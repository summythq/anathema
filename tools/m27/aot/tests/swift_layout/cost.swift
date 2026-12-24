// What a conversion costs, for values like those SwiftUI hands to AttributeGraph. Build: see cost.sh.
import SwiftUI
struct Row: View { var title: Text; var icon: Image?; var on: Binding<Bool>; var body: some View { HStack { icon; title } } }
func cost<T>(_ name: String, _ v: T) {
    let md = unsafeBitCast(T.self as Any.Type, to: UnsafeRawPointer.self), build = swl_test_build_ns(md)
    let t = swl_type_of(swl_test_env(), md), why = swl_reason(t)
    let ns = withUnsafeBytes(of: v) { why == 0 ? swl_test_ns(md, $0.baseAddress!, 1, 2_000_000) : 0 }
    print(String(format: "%5.1f ns  build %7.1f us  %4d bytes  %@  %@", ns, build / 1000, MemoryLayout<T>.size, why != 0 ? "refused \(why)" : swl_is_same(t) != 0 ? "same" : "converts", name))
}
let t = Text("a"), b = Binding.constant(true), env = t.environment(\.isEnabled, true)
cost("Int", 5); cost("Text", t); cost("Text?", Text?.some(t)); cost("Text?? nil", Text??.none); cost("Text?? value", Text??.some(t))
cost("Image", Image(systemName: "x")); cost("Color?", Color?.some(.red)); cost("Font??", Font??.some(.body)); cost("AnyView", AnyView(t)); cost("Transaction?", Transaction?.none)
cost("Binding<Bool>", b); cost("State<Int>", State(initialValue: 1)); cost("Row", Row(title: t, icon: nil, on: b))
cost("Text.environment", env); cost("Text.environment??", Optional<Optional<_>>.some(.some(env)))
cost("Text.padding.background", t.padding().background(Color.red)); cost("VStack{Text;Text?;Row}", VStack { t; Optional(t); Row(title: t, icon: nil, on: b) })
cost("if/else", Group { if CommandLine.arguments.count > 0 { t } else { Image(systemName: "x") } })
cost("HStack of 8", HStack { t; t; Optional(env); Optional(env); t; Spacer(); Divider(); Row(title: t, icon: nil, on: b) })
cost("Button", Button("x") {}); cost("List", List { t }); cost("ScrollView", ScrollView { t }); cost("Toggle", Toggle("x", isOn: b))
cost("(Text??, Text??, Int)", (Text??.none, Text??.some(t), 5)); cost("Any(Int)", 5 as Any); cost("Any(Text??)", (Text??.none) as Any)
