// The helper is translated to x86_64 by m27aot, which understands chained fixups but not the classic lazy-binding stubs
// ld uses below macOS 12 (the translated binary jumps into an arm stub helper and faults on its first libc call).
// Ask for chained fixups whatever the deployment target is.
fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        println!("cargo:rustc-link-arg-bins=-Wl,-fixup_chains");
    }
}
