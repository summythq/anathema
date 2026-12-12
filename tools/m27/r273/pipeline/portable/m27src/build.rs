// liblzraven (https://github.com/anat0m1a/liblzraven, 0BSD) is built by 05-src-portable.sh, which passes its
// build directory here.
fn main() {
    println!("cargo:rerun-if-env-changed=LZRAVEN_LIB_DIR");
    let dir = std::env::var("LZRAVEN_LIB_DIR").expect("set LZRAVEN_LIB_DIR to the directory with liblzraven.a");
    println!("cargo:rustc-link-search=native={dir}");
    println!("cargo:rustc-link-lib=static=lzraven");
}
