//! Swift extra inhabitants through the real rt/aot_abi.c: the arm-rule value witnesses and the call bridge that converts
//! nested Optionals (tests/swift_xi/main.c). Needs clang and an x86_64 Linux host; elsewhere there is nothing to run.
#![cfg(all(target_os = "linux", target_arch = "x86_64"))]
use std::path::Path;
use std::process::Command;

#[test]
fn extra_inhabitants_follow_the_arm_rule() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let cc = std::env::var("M27AOT_CC").unwrap_or_else(|_| "clang".into());
    if Command::new(&cc).arg("--version").output().is_err() {
        eprintln!("no {cc}: skipped");
        return;
    }
    let bin = std::env::temp_dir().join(format!("m27aot-swift-xi-{}", std::process::id()));
    let run = |c: &mut Command| {
        let o = c.output().unwrap();
        (o.status.success(), format!("{}\n{}{}", o.status, String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr)))
    };
    let (ok, out) = run(Command::new(&cc)
        .args(["--target=x86_64-linux-gnu", "-D_GNU_SOURCE", "-O1", "-w", "-rdynamic", "-no-pie", "-I"])
        .arg(root.join("tests/linux_rt"))
        .arg("-I")
        .arg(root.join("rt"))
        .args([root.join("tests/swift_xi/main.c"), root.join("rt/aot_x86.s")])
        .args(["-lm", "-o"])
        .arg(&bin));
    assert!(ok, "{out}");
    let (ok, out) = run(&mut Command::new(&bin));
    // the copies answer as a real arm64 libswiftCore does (tests/swift_xi/arm64_ref.c)
    let probe = Command::new(&bin).arg("probe").output().unwrap();
    let _ = std::fs::remove_file(&bin);
    assert!(ok, "{out}");
    assert_eq!(String::from_utf8_lossy(&probe.stdout), include_str!("swift_xi/arm64.expected"));
}
