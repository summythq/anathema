//! A plain `cargo build` of the loader has no time stamp and no debug id either. Paths are only left out by
//! tools/build-loader.sh, which everything that ships a loader builds it with.
fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("uefi") {
        println!("cargo:rustc-link-arg-bins=/Brepro");
        println!("cargo:rustc-link-arg-bins=/DEBUG:NONE");
    }
}
