//! Value witnesses of Swift's Optional that the program calls with values in arm64's form, through the real rt/aot_abi.c
//! (tests/swift_optional/main.c). Needs clang and an x86_64 Linux host; elsewhere there is nothing to run.
#![cfg(all(target_os = "linux", target_arch = "x86_64"))]
use std::path::Path;
use std::process::Command;

#[test]
fn empty_optionals_in_optionals_keep_the_arm_rule() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let cc = std::env::var("M27AOT_CC").unwrap_or_else(|_| "clang".into());
    if Command::new(&cc).arg("--version").output().is_err() {
        eprintln!("no {cc}: skipped");
        return;
    }
    let bin = std::env::temp_dir().join(format!("m27aot-swift-optional-{}", std::process::id()));
    let run = |c: &mut Command| {
        let o = c.output().unwrap();
        (o.status.success(), format!("{}\n{}{}", o.status, String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr)))
    };
    let (ok, out) = run(Command::new(&cc)
        .args(["--target=x86_64-linux-gnu", "-D_GNU_SOURCE", "-O1", "-w", "-Wno-error=incompatible-pointer-types", "-rdynamic", "-no-pie", "-Wl,--unresolved-symbols=ignore-all", "-I"])
        .arg(root.join("tests/linux_rt"))
        .arg("-I")
        .arg(root.join("rt"))
        .args([root.join("tests/swift_optional/main.c"), root.join("rt/aot_x86.s")])
        .args(["-lm", "-o"])
        .arg(&bin));
    assert!(ok, "{out}");
    let (ok, out) = run(&mut Command::new(&bin));
    let _ = std::fs::remove_file(&bin);
    assert!(ok, "{out}");
}
