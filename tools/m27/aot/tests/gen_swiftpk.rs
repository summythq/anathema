//! gen_swiftpk.py's own check (tests/gen_swiftpk_test.py): it writes src/swiftpk_db.rs from the callees' stack loads.
use std::path::Path;
use std::process::Command;

#[test]
fn a_16_byte_load_fills_two_slots() {
    let test = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/gen_swiftpk_test.py");
    let Ok(o) = Command::new("python3").arg(test).output() else {
        eprintln!("no python3: skipped");
        return;
    };
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
}
