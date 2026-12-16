// SwiftUI modifiers that call ViewBuilder closures of the recompiled binary. SwiftUI calls the message closure of
// confirmationDialog(_:isPresented:titleVisibility:actions:message:) from a call followed by `sub rsp, 8`, which
// m27aot's entry took for the return of an async (callee-pop) function and answered with `ret 8`: the dialog cases
// faulted in swift_getGenericMetadata. Each case prints the modifier's type; the output must match the native x86_64
// run, which tests/swiftui_dialog_test.expected holds.
// Build (macOS):  swiftc -O -target arm64-apple-macos27.0 tests/swiftui_dialog_test.swift -o swd
// Build (Linux, a swift.org toolchain TC and the macOS 27 SDK): the toolchain's resource dir holds Linux os/, dispatch/,
// Block/ and CoreFoundation/ headers that hide the SDK's, and finds SwiftShims only for Linux targets, so use a copy
// without them; and ld64.lld 23 or newer (the toolchain's lld 21 does not link for macOS 27):
//   mkdir rd; for f in $TC/usr/lib/swift/*; do case ${f##*/} in os|dispatch|Block|CoreFoundation|_FoundationCShims|
//     _foundation_unicode|linux|embedded) ;; *) ln -s $f rd/ ;; esac; done; ln -s shims rd/SwiftShims
//   swiftc -O -target arm64-apple-macos27.0 -sdk $SDK -resource-dir rd -Xclang-linker -fuse-ld=lld \
//     -Xclang-linker --ld-path=$(command -v ld64.lld) tests/swiftui_dialog_test.swift -o swd
// Run in a 27.3 guest:  m27aot swd -o swd.x86 --work w;  ./swd.x86 | cmp - tests/swiftui_dialog_test.expected
import SwiftUI

var flag = false
let binding = Binding<Bool>(get: { flag }, set: { flag = $0 })

@inline(never) func dialogWithMessage() -> some View {
    Text("x").confirmationDialog("Go back?", isPresented: binding, titleVisibility: .visible) {
        Button("Undo update") {}
        Button("Cancel", role: .cancel) {}
    } message: {
        Text("Your files are not touched.")
    }
}
@inline(never) func dialog() -> some View {
    Text("x").confirmationDialog("Go back?", isPresented: binding, titleVisibility: .visible) { Button("Undo") {} }
}
@inline(never) func dialogConstantBinding() -> some View {
    Text("x").confirmationDialog("t", isPresented: .constant(false)) { Text("a") } message: { Text("m") }
}
@inline(never) func dialogTextTitle() -> some View {
    Text("x").confirmationDialog(Text("t"), isPresented: binding, titleVisibility: .visible) { Text("a") } message: { Text("m") }
}
@inline(never) func alertWithMessage() -> some View {
    Text("x").alert("t", isPresented: binding) { Button("OK") {} } message: { Text("m") }
}
@inline(never) func sheet() -> some View {
    Text("x").sheet(isPresented: binding) { Text("s") }
}
@inline(never) func overlay() -> some View {
    Text("x").overlay { Text("o") }
}

print(type(of: dialogWithMessage()))
print(type(of: dialog()))
print(type(of: dialogConstantBinding()))
print(type(of: dialogTextTitle()))
print(type(of: alertWithMessage()))
print(type(of: sheet()))
print(type(of: overlay()))
print("done")
