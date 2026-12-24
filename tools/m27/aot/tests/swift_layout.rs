//! The Swift value layout converter (rt/aot_swlayout.c) against bytes recorded on a Mac: tests/swift_layout/oracle.sh
//! built the same Swift types natively for arm64 and for x86_64 and dumped their values.
use std::path::Path;
use std::process::Command;

#[test]
fn recorded_values_convert_both_ways() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let cc = std::env::var("CC").unwrap_or_else(|_| "cc".into());
    if Command::new(&cc).arg("--version").output().is_err() {
        eprintln!("skipped: no C compiler");
        return;
    }
    let bin = std::env::temp_dir().join(format!("m27aot-swlayout-{}", std::process::id()));
    let o = Command::new(&cc)
        .args(["-std=gnu11", "-O2", "-Wall", "-Wextra", "-Werror", "-o"])
        .arg(&bin)
        .args([root.join("tests/swift_layout/replay.c"), root.join("rt/aot_swlayout.c")])
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let run = |arg: &str| {
        let o = Command::new(&bin).arg(root.join("tests/swift_layout/fixture.txt")).arg(arg).output().unwrap();
        (o.status.success(), String::from_utf8_lossy(&o.stdout).into_owned())
    };
    let (with, out) = run("on");
    let (without, plain) = run("off"); // succeeds if some values are wrong when left alone
    let _ = std::fs::remove_file(&bin);
    assert!(with, "{out}");
    assert!(without, "the recording holds no value that differs: {plain}");
    println!("{out}without the converter: {plain}");
}
