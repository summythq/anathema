//! The anathema-core command line program; everything it does lives in the library (src/lib.rs).

fn main() {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    std::process::exit(anathema_core::run_cli(&argv));
}
