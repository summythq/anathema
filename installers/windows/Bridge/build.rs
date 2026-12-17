// The writer runs as administrator from a folder the user can write to, so its imported DLLs
// are loaded from System32 only (LOAD_LIBRARY_SEARCH_SYSTEM32).
fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        println!("cargo:rustc-link-arg-bins=/DEPENDENTLOADFLAG:0x800");
    }
}
