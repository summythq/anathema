//! `anathema-core licenses > THIRD_PARTY.txt` is how a bundle gets its notices file.

#[test]
fn licenses_prints_the_notices_and_nothing_else() {
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_anathema-core")).arg("licenses").output().unwrap();
    assert!(out.status.success());
    let text = String::from_utf8(out.stdout).unwrap();
    let last = text.lines().rev().find(|l| !l.trim().is_empty()).unwrap();
    assert!(!last.starts_with("{\"") && !last.contains("\"event\""), "an event line follows the notices: {last}");
    assert_eq!(text, anathema_core::third_party_notices());
}
