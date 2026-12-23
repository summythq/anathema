//! How much room macOS needs beside other systems is the graphical installer's rule (`need_beside`, its `REGION_MIN`).
//! "Make room for macOS" must ask Windows for at least that, so the number is read from the installer's source here
//! instead of being written down a second time. A change that can't be read fails the build.

use std::path::Path;

fn main() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/m27/gui/installer/src/model.rs");
    println!("cargo:rerun-if-changed={}", path.display());
    println!("cargo:rerun-if-changed=build.rs");
    let source = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("reading {}: {e}", path.display()));
    let need = value(&source, "REGION_MIN", 0).unwrap_or_else(|| panic!("REGION_MIN can't be read from {}", path.display()));
    println!("cargo:rustc-env=ANATHEMA_NEED_BESIDE={need}");
}

/// `pub const NAME: u64 = <sum of products of numbers and other such constants>;`
fn value(source: &str, name: &str, depth: u32) -> Option<u64> {
    match name {
        "MIB" => return Some(1 << 20),
        "GIB" => return Some(1 << 30),
        _ => {}
    }
    if depth > 8 {
        return None;
    }
    let start = format!("pub const {name}: u64 =");
    let expression = source.lines().find_map(|l| l.trim().strip_prefix(&start))?.split(';').next()?;
    expression.split('+').try_fold(0u64, |sum, term| {
        let product = term.split('*').try_fold(1u64, |product, factor| {
            let factor = factor.trim();
            let n = factor.replace('_', "").parse().ok().or_else(|| value(source, factor, depth + 1))?;
            product.checked_mul(n)
        })?;
        sum.checked_add(product)
    })
}
