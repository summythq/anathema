use std::process::Command;

// M27AOT_CL_VMEM (removed: its programs drew nothing) fails loudly, and nothing is written
#[test]
fn removed_vmem_mode_is_an_error() {
    let dir = std::env::temp_dir().join(format!("m27aot-vmem-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let out = dir.join("out");
    let r = Command::new(env!("CARGO_BIN_EXE_m27aot"))
        .env("M27AOT_CL_VMEM", "1")
        .args(["/nonexistent/input", "-o"])
        .arg(&out)
        .arg("--work")
        .arg(dir.join("work"))
        .args(["--backend", "cranelift"])
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&r.stderr);
    assert!(!r.status.success());
    assert!(err.contains("VMEM mode was removed"), "{err}");
    assert!(!out.exists());
    let _ = std::fs::remove_dir_all(&dir);
}
