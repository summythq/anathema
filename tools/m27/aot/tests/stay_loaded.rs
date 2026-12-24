//! A translated library that the program unloads (WindowServer and its HID plug-ins): threads that ran its code end after
//! that, and call what the runtime had registered. Through the real rt/aot_rt.c in a shared library (tests/stay_loaded).
//! Needs clang and an x86_64 Linux host; elsewhere there is nothing to run.
#![cfg(all(target_os = "linux", target_arch = "x86_64"))]
use std::path::Path;
use std::process::Command;

#[test]
fn an_unloaded_library_keeps_what_threads_still_call() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let cc = std::env::var("M27AOT_CC").unwrap_or_else(|_| "clang".into());
    if Command::new(&cc).arg("--version").output().is_err() {
        eprintln!("no {cc}: skipped");
        return;
    }
    let dir = std::env::temp_dir().join(format!("m27aot-stay-loaded-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (lib, bin) = (dir.join("lib.so"), dir.join("main"));
    let run = |c: &mut Command| {
        let o = c.output().unwrap();
        (o.status.success(), format!("{}\n{}{}", o.status, String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr)))
    };
    let (ok, out) = run(Command::new(&cc)
        .args(["--target=x86_64-linux-gnu", "-D_GNU_SOURCE", "-O1", "-w", "-Wno-error=incompatible-pointer-types", "-Wno-int-conversion"])
        .args(["-shared", "-fPIC", "-Wl,-Bsymbolic,-z,lazy", "-Wl,--unresolved-symbols=ignore-all", "-I"])
        .arg(root.join("tests/linux_rt"))
        .arg("-I")
        .arg(root.join("rt"))
        .arg(root.join("tests/stay_loaded/lib.c"))
        .args(["-lm", "-pthread", "-o"])
        .arg(&lib));
    assert!(ok, "{out}");
    let (ok, out) = run(Command::new(&cc)
        .args(["--target=x86_64-linux-gnu", "-O1", "-w", "-rdynamic"])
        .arg(root.join("tests/stay_loaded/main.c"))
        .args(["-ldl", "-pthread", "-o"])
        .arg(&bin));
    assert!(ok, "{out}");
    // each pointer into the library by itself, then both, as in WindowServer
    let got: Vec<_> = ["key", "hook", "none"].map(|without| (without, run(Command::new(&bin).arg(&lib).arg(without)))).into();
    let _ = std::fs::remove_dir_all(&dir);
    for (without, (ok, out)) in got {
        assert!(ok, "without {without}: {out}");
    }
}
