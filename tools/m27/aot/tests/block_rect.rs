//! Typed entries of blocks that take or return a struct by value, from x86_64 and from another translated image
//! (tests/block_rect/main.c, tests/block_sret/main.c). Needs clang and an x86_64 Linux host; elsewhere there is nothing
//! to run.
#![cfg(all(target_os = "linux", target_arch = "x86_64"))]
use std::path::Path;
use std::process::Command;

fn run_program(name: &str, rt: &[&str], args: &[&str]) {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let cc = std::env::var("M27AOT_CC").unwrap_or_else(|_| "clang".into());
    if Command::new(&cc).arg("--version").output().is_err() {
        eprintln!("no {cc}: skipped");
        return;
    }
    let bin = std::env::temp_dir().join(format!("m27aot-{name}-{}", std::process::id()));
    let run = |c: &mut Command| {
        let o = c.output().unwrap();
        (o.status.success(), format!("{}\n{}{}", o.status, String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr)))
    };
    let (ok, out) = run(Command::new(&cc)
        .args(["--target=x86_64-linux-gnu", "-D_GNU_SOURCE", "-O1", "-w", "-no-pie", "-I"])
        .arg(root.join("tests/linux_rt"))
        .arg("-I")
        .arg(root.join("rt"))
        .arg(root.join("tests").join(name).join("main.c"))
        .args(rt.iter().map(|f| root.join("rt").join(f)))
        .args(args)
        .args(["-lm", "-o"])
        .arg(&bin));
    assert!(ok, "{out}");
    let (ok, out) = run(&mut Command::new(&bin));
    let _ = std::fs::remove_file(&bin);
    assert!(ok, "{out}");
}

#[test]
fn block_rect_typed_entry() {
    run_program("block_rect", &["aot_x86.s"], &["-rdynamic", "-Wl,--unresolved-symbols=ignore-all"]);
}

/// The caller in another image has set x8 for a struct returned in memory (aot_icall_sret).
#[test]
fn block_sret_typed_entry() {
    run_program(
        "block_sret",
        &["aot_abi.c", "aot_x86.s"],
        &["-Wno-error=incompatible-pointer-types", "-Wno-int-conversion", "-Wl,--unresolved-symbols=ignore-all", "-pthread"],
    );
}
