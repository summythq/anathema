//! m27aot: ahead-of-time recompiler from arm64/arm64e Mach-O executables to native x86_64.
//!
//! usage: m27aot <input> -o <output> [--name NAME] [--work DIR] [--entitlements FILE] [--jobs N] [--keep]
//!
//! Portable mode (default off macOS, or --portable / M27AOT_PORTABLE=1) needs no Apple tools: the
//! runtime objects come prebuilt from `m27aot --build-rt DIR` (run once on macOS; --rt-objs DIR or
//! M27AOT_RT_OBJS selects them, default rt/prebuilt), the generated code compiles without an SDK,
//! the objects are merged and the image is ad-hoc signed by this program.
//!   --sdkfree            with --build-rt: use rt/sdkfree instead of the macOS SDK (default off macOS)
//!   --no-sign            leave the output unsigned
//!   --rust-sign          sign with the built-in signer even on macOS
//!   --linker-signed      ld64-style signature (flags 0x20002, CodeDirectory only)
//!   --dump-ents FILE     print FILE's XML entitlements (as embedded in its signature) to stdout
//!   --dump-ident FILE    print FILE's code signing identifier
//!   --arch FILE          print FILE's architecture: x86_64, arm64, arm64e, fat or other (instead of lipo -archs)
//!   --check-rt DIR       fail unless the runtime objects in DIR define every symbol translated code can use
//!   --sign FILE          just (re)sign FILE in place [--ident ID] [--entitlements FILE]
//!   --keep-requirements  copy the original's requirements set (designated requirement) into the signature; also
//!                        M27AOT_KEEP_REQS=1. Only for builds whose trust cache lists the output (r273 does this).
//!                        The original's CodeDirectory platform byte is always copied.

mod argdump;
mod bridge;
mod callsites;
#[cfg(feature = "cranelift")]
mod clif;
#[cfg(feature = "cranelift")]
mod glue;
mod csig_db;
mod swiftdoors;
mod swift_demangle;
mod swift_private_db;
mod swift_sig;
mod swift_types_db;
mod swiftpk_db;
mod swiftxi;
mod cfg;
mod codesign;
mod decode;
mod eh;
mod entries;
mod itanium;
mod libcxx;
mod lift;
mod link;
mod macho;
mod objc;
mod progfix;
mod rtsyms;
mod variadic_db;
mod x86names;

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;

fn run(cmd: &mut Command) -> Result<(), String> {
    let out = cmd.output().map_err(|e| format!("{cmd:?}: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "{:?} failed:\n{}{}",
            cmd,
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr).lines().take(40).collect::<Vec<_>>().join("\n")
        ));
    }
    Ok(())
}

/// FNV-1a over the runtime sources, to notice prebuilt objects that are out of date
fn rt_stamp(rtdir: &Path) -> String {
    let mut h: u64 = 0xcbf29ce484222325;
    for f in ["aot.h", "aot_pop.h", "aot_rt.c", "aot_abi.c", "aot_eh.c", "aot_x86.s", "aot_cxx.cpp", "aot_spatial.s"] {
        for b in std::fs::read(rtdir.join(f)).unwrap_or_default() {
            h = (h ^ b as u64).wrapping_mul(0x100000001b3);
        }
    }
    format!("{h:016x}")
}

/// Headers of rt/ that the generated code includes: aot.h and, recursively, any local header
/// it includes with quotes. These ship next to the prebuilt objects so a portable install needs no source tree.
fn rt_headers(rtdir: &Path) -> Vec<String> {
    let mut found: Vec<String> = vec![];
    let mut todo = vec!["aot.h".to_string()];
    while let Some(h) = todo.pop() {
        if found.contains(&h) {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(rtdir.join(&h)) else { continue };
        for line in text.lines() {
            if let Some(rest) = line.trim_start().strip_prefix("#include \"") {
                if let Some(name) = rest.split('"').next() {
                    todo.push(name.to_string());
                }
            }
        }
        found.push(h);
    }
    found.sort();
    found
}

/// The include directory for generated code: in portable mode the rt-objs dir when it holds aot.h,
/// else the baked source dir, else an error naming both.
fn resolve_inc_dir(rt_objs_dir: Option<&Path>, baked: &Path) -> Result<PathBuf, String> {
    if let Some(d) = rt_objs_dir {
        if d.join("aot.h").exists() {
            return Ok(d.to_path_buf());
        }
    }
    if baked.join("aot.h").exists() {
        return Ok(baked.to_path_buf());
    }
    Err(format!(
        "aot.h not found in {} (runtime objects dir) or {} (build-time rt dir)",
        rt_objs_dir.map(|d| d.display().to_string()).unwrap_or_else(|| "<none>".into()),
        baked.display()
    ))
}

// aot_swhook.c first: it defines what aot_rt.c only has weakly, and the first definition counts (Obj::merge)
const RT_FILES: [&str; 8] = ["aot_swhook.c", "aot_rt.c", "aot_abi.c", "aot_eh.c", "aot_x86.s", "aot_cxx.cpp", "aot_swlayout.c", "aot_spatial.s"];

/// The compiler command for one source file. `portable_inc` is the compiler's own header
/// directory when no SDK may be used (the generated code only needs stdint.h and stddef.h).
fn cc_command(cc: &str, file: &Path, obj: &Path, opt: &str, rtdir: &Path, work: &Path, portable_inc: Option<&Path>) -> Command {
    let cxx = file.extension().is_some_and(|e| e == "cpp");
    let mut cmd = Command::new(if cxx && cc == "clang" { "clang++" } else { cc });
    if cxx {
        cmd.args(["-std=c++17", "-fno-exceptions"]);
    }
    cmd.args(["-target", "x86_64-apple-macos14.0", "-c", "-fno-stack-protector", "-fno-common"])
        .args(["-fno-asynchronous-unwind-tables", "-fno-unwind-tables", "-mcx16", "-ffp-contract=off"])
        // the program may have set another rounding mode: no constant folding, no `0 - x` as a shortcut for a conversion
        .arg("-frounding-math")
        .args(["-Wno-unused-label", "-Wno-unused-variable", "-Wno-unused-but-set-variable"])
        .arg(opt);
    if let Some(inc) = portable_inc {
        cmd.arg("-nostdinc").arg("-isystem").arg(inc);
    }
    cmd.arg("-I").arg(rtdir).arg("-I").arg(work).arg(file).arg("-o").arg(obj);
    cmd
}

/// Find a clang for the portable path (M27AOT_CC, then clang, clang-NN) and its builtin header dir.
fn find_cc() -> Result<(String, PathBuf), String> {
    let mut cands: Vec<String> = std::env::var("M27AOT_CC").ok().into_iter().collect();
    cands.extend(["clang", "clang-21", "clang-20", "clang-19", "clang-18", "clang-17"].map(String::from));
    for c in cands {
        if let Ok(o) = Command::new(&c).arg("-print-resource-dir").output() {
            if o.status.success() {
                let dir = PathBuf::from(String::from_utf8_lossy(&o.stdout).trim()).join("include");
                return Ok((c, dir));
            }
        }
    }
    Err("no clang found (set M27AOT_CC)".into())
}

/// `--build-rt DIR`: compile the runtime once into x86_64 objects. Needs macOS and its SDK, or with
/// `--sdkfree` (the default off macOS, or M27AOT_SDKFREE=1) only clang plus rt/sdkfree. The C++ part
/// (aot_cxx.cpp) additionally needs libc++ headers: M27AOT_LIBCXX_INC (see rt/sdkfree/README).
fn build_rt(outdir: &str, opt: &str, jobs: usize, sdkfree: bool) -> Result<(), String> {
    let rtdir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("rt");
    let free = if sdkfree { Some(find_cc()?) } else { None };
    let out = PathBuf::from(outdir);
    std::fs::create_dir_all(&out).map_err(|e| e.to_string())?;
    let next = std::sync::atomic::AtomicUsize::new(0);
    let errs = std::sync::Mutex::new(vec![]);
    std::thread::scope(|sc| {
        for _ in 0..jobs.min(RT_FILES.len()) {
            sc.spawn(|| loop {
                let k = next.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                if k >= RT_FILES.len() {
                    break;
                }
                let obj = out.join(format!("{}.o", RT_FILES[k]));
                if free.is_some() && RT_FILES[k].ends_with(".cpp") && std::env::var_os("M27AOT_LIBCXX_INC").is_none() {
                    eprintln!("m27aot: warning: {} skipped, set M27AOT_LIBCXX_INC (rt/sdkfree/fetch-libcxx.sh)", RT_FILES[k]);
                    continue;
                }
                let mut cmd = match &free {
                    Some((cc, inc)) => {
                        // libc++ headers (LLVM's, not Apple's, not part of sdkfree) must precede the compiler's own
                        // header dir, which must precede rt/sdkfree
                        let cxx_inc = if RT_FILES[k].ends_with(".cpp") { std::env::var("M27AOT_LIBCXX_INC").ok() } else { None };
                        let first = cxx_inc.as_deref().map(Path::new).unwrap_or(inc);
                        let mut c = cc_command(cc, &rtdir.join(RT_FILES[k]), &obj, opt, &rtdir, &out, Some(first));
                        if cxx_inc.is_some() {
                            c.arg("-nostdinc++").arg("-isystem").arg(inc);
                        }
                        c.arg("-isystem").arg(rtdir.join("sdkfree"));
                        c
                    }
                    None => cc_command("clang", &rtdir.join(RT_FILES[k]), &obj, opt, &rtdir, &out, None),
                };
                if let Err(e) = run(&mut cmd) {
                    errs.lock().unwrap().push(e);
                }
            });
        }
    });
    let errs = errs.into_inner().unwrap();
    if !errs.is_empty() {
        return Err(errs.join("\n"));
    }
    for h in rt_headers(&rtdir) {
        std::fs::copy(rtdir.join(&h), out.join(&h)).map_err(|e| format!("{h}: {e}"))?;
    }
    std::fs::write(out.join("rt.stamp"), rt_stamp(&rtdir)).map_err(|e| e.to_string())?;
    eprintln!("m27aot: runtime objects in {outdir}");
    Ok(())
}

#[cfg(test)]
mod rt_tests {
    /// Installers are made on Linux, where the runtime is built with the declarations in rt/sdkfree alone: a function
    /// used in rt/ and not declared there, or a pointer type an SDK build only warns about, stops the image build.
    #[test]
    fn the_runtime_builds_without_an_sdk() {
        if super::find_cc().is_err() {
            return; // no clang here
        }
        let d = std::env::temp_dir().join(format!("m27aot-rt-{}", std::process::id()));
        let r = super::build_rt(d.to_str().unwrap(), "-O1", 4, true);
        let _ = std::fs::remove_dir_all(&d);
        r.unwrap();
    }
}

/// The output is a program for macOS: on a Unix build host it gets 0755 here; elsewhere (Windows) the host has no
/// modes and the image writer takes the mode from the entry lists.
fn set_executable(path: &str) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).map_err(|e| format!("{path}: {e}"))?;
    }
    #[cfg(not(unix))]
    std::fs::metadata(path).map_err(|e| format!("{path}: {e}"))?;
    Ok(())
}

#[cfg(test)]
mod resign_tests {
    use crate::codesign::{self, tests as cs};

    /// `--sign FILE` (no input to take them from) keeps the requirements set and platform byte FILE already has
    #[test]
    fn sign_in_place_keeps_the_designated_requirement_and_platform() {
        let dr = cs::apple_dr();
        let signed = codesign::sign(cs::tiny_macho(), &cs::opts(Some(&dr), 27)).unwrap();
        let p = std::env::temp_dir().join(format!("m27aot-resign-{}", std::process::id()));
        std::fs::write(&p, &signed).unwrap();
        super::rust_sign(p.to_str().unwrap(), "x", Some("com.apple.airport.airportd".into()), None, None, false, true).unwrap();
        let id = codesign::read_identity(&std::fs::read(&p).unwrap());
        std::fs::remove_file(&p).unwrap();
        assert_eq!(id.reqs.as_deref(), Some(&dr[..]));
        assert_eq!(id.platform, 27);
        assert_eq!(id.ident.as_deref(), Some("com.apple.airport.airportd"));
    }

    /// a translation takes them from the input (`like`), not from whatever the output file had
    #[test]
    fn translation_takes_them_from_the_input() {
        let dr = cs::apple_dr();
        let input = codesign::sign(cs::tiny_macho(), &cs::opts(Some(&dr), 27)).unwrap();
        let like = codesign::read_identity(&input);
        let p = std::env::temp_dir().join(format!("m27aot-like-{}", std::process::id()));
        std::fs::write(&p, cs::tiny_macho()).unwrap();
        super::rust_sign(p.to_str().unwrap(), "x", None, None, Some(&like), false, true).unwrap();
        let id = codesign::read_identity(&std::fs::read(&p).unwrap());
        assert_eq!((id.reqs.as_deref(), id.platform), (Some(&dr[..]), 27));
        // without keep_reqs (no trust cache in this build): the platform byte still, but the empty requirements set
        std::fs::write(&p, cs::tiny_macho()).unwrap();
        super::rust_sign(p.to_str().unwrap(), "x", None, None, Some(&like), false, false).unwrap();
        let id = codesign::read_identity(&std::fs::read(&p).unwrap());
        std::fs::remove_file(&p).unwrap();
        assert_eq!((id.reqs.as_deref(), id.platform), (None, 27), "no designated requirement in the output");
    }
}

#[cfg(test)]
mod set_executable_tests {
    #[test]
    fn output_mode() {
        let p = std::env::temp_dir().join(format!("m27aot-mode-{}", std::process::id()));
        std::fs::write(&p, b"x").unwrap();
        super::set_executable(p.to_str().unwrap()).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&p).unwrap().permissions().mode() & 0o7777, 0o755);
        }
        std::fs::remove_file(&p).unwrap();
        assert!(super::set_executable(p.to_str().unwrap()).is_err());
    }
}

/// Sign `path` with the built-in signer (ad hoc, no team id). `like` supplies identifier and entitlements to keep:
/// the input's entitlements are carried over unless `ents` (a file) overrides them; the identifier is `ident`, else the
/// input's, else `fallback` (the output's file name; for unsigned inputs only).
/// The CodeDirectory platform byte comes from the original: `like` when there is one, else the signature `path`
/// already has (`--sign` re-signs a file in place, e.g. importcheck's weakened builds, which then keep what their first
/// signature carried). The original's requirements set (Apple's designated requirement, `identifier "x" and anchor
/// apple`) is copied the same way, but only with `keep_reqs`: our ad-hoc code satisfies that requirement only when the
/// build's trust cache lists it, so a build without one (and a translated third-party app, whose DR names its
/// developer's certificate) keeps the empty set and its cdhash DR.
fn rust_sign(path: &str, fallback: &str, ident: Option<String>, ents: Option<&str>, like: Option<&codesign::Identity>, linker_signed: bool, keep_reqs: bool) -> Result<(), String> {
    let buf = std::fs::read(path).map_err(|e| format!("{path}: {e}"))?;
    let own;
    let orig = match like {
        Some(l) => l,
        None => {
            own = codesign::read_identity(&buf);
            &own
        }
    };
    let ident = ident
        .or_else(|| like.and_then(|l| l.ident.clone()))
        .unwrap_or_else(|| fallback.to_string());
    let mut ents_bytes = match ents {
        Some(f) => Some(std::fs::read(f).map_err(|e| format!("{f}: {e}"))?),
        None => like.and_then(|l| l.ents_xml.as_ref()).filter(|x| x.len() > 8).map(|x| x[8..].to_vec()),
    };
    if let Some(less) = ents_bytes.as_deref().map(|e| codesign::without_left_out(&ident, e)).transpose()?.flatten() {
        eprintln!("m27aot: {ident}: signed without an entitlement our build leaves out (codesign.rs, LEFT_OUT)");
        ents_bytes = Some(less);
    }
    // the input's DER blob is reused when its XML blob is the very file given
    let der = match (like, &ents_bytes) {
        (Some(l), Some(e)) if l.ents_xml.as_deref().map(|x| &x[8..]) == Some(&e[..]) => l.ents_der.as_deref(),
        _ => None,
    };
    let reqs = if keep_reqs { orig.reqs.as_deref() } else { None };
    if keep_reqs && !orig.other_req_types.is_empty() {
        // Apple's 27.3 binaries carry only a DR; a change in Apple's signing should show in the build log
        eprintln!("m27aot: {fallback}: the original's requirements also have type(s) {:?}; only the designated requirement is copied", orig.other_req_types);
    }
    let opts = codesign::SignOpts { ident: &ident, ents: ents_bytes.as_deref(), ents_der: der, linker_signed, reqs, platform: orig.platform };
    let out = codesign::sign(buf, &opts)?;
    std::fs::write(path, out).map_err(|e| format!("{path}: {e}"))
}

/// Move the finished output from --work to -o: a rename, or across file systems a copy to a temporary name beside -o and
/// a rename, so -o is never seen half written.
fn finish_output(tmp: &Path, output: &str) -> Result<(), String> {
    if std::fs::rename(tmp, output).is_ok() {
        return Ok(());
    }
    let part = format!("{output}.m27aot-part-{}", std::process::id());
    let r = std::fs::copy(tmp, &part).map_err(|e| format!("{part}: {e}")).and_then(|_| std::fs::rename(&part, output).map_err(|e| format!("{output}: {e}")));
    if r.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    let _ = std::fs::remove_file(tmp);
    r
}

/// A Qt plugin (a section named qtmetadata) goes out as a fat file: the translated x86_64 slice, which dyld loads, and
/// the input's arm64 slice as it was. QtCore was built for arm64 and its plugin loader reads the plugin file itself,
/// takes the slice of its own architecture and checks the metadata there before it loads the plugin; with only an
/// x86_64 slice it rejects every plugin ("not a valid Mach-O binary (wrong architecture)") and finds no platform plugin.
/// The arm64 slice is never mapped as code. None of Qt's code is involved, so any Qt version works this way.
pub fn qt_plugin(m: &macho::Macho) -> bool {
    m.segs.iter().any(|s| s.sects.iter().any(|x| x.name == "qtmetadata"))
}

/// The fat file of the x86_64 image `x86` and the arm64 image `arm` (both thin), slices 16 KB aligned, x86_64 first.
pub fn fat_with_arm64(x86: &[u8], arm: &[u8]) -> Result<Vec<u8>, String> {
    const ALIGN: usize = 1 << 14;
    let up = |n: usize| (n + ALIGN - 1) & !(ALIGN - 1);
    let rd = |b: &[u8], o: usize| u32::from_le_bytes(b[o..o + 4].try_into().unwrap());
    if x86.len() < 12 || arm.len() < 12 || rd(x86, 0) != 0xfeedfacf || rd(arm, 0) != 0xfeedfacf || rd(x86, 4) != 0x0100_0007 || rd(arm, 4) != 0x0100_000c {
        return Err("fat output: not a thin x86_64 and a thin arm64 image".into());
    }
    let (xo, ao) = (ALIGN, up(ALIGN + x86.len()));
    if ao + arm.len() > u32::MAX as usize {
        return Err("fat output: past 4 GB".into());
    }
    let mut out = vec![0u8; ao + arm.len()];
    out[0..8].copy_from_slice(&[0xca, 0xfe, 0xba, 0xbe, 0, 0, 0, 2]);
    for (k, (img, off)) in [(x86, xo), (arm, ao)].into_iter().enumerate() {
        let e = 8 + k * 20;
        out[e..e + 4].copy_from_slice(&rd(img, 4).to_be_bytes());
        out[e + 4..e + 8].copy_from_slice(&rd(img, 8).to_be_bytes());
        out[e + 8..e + 12].copy_from_slice(&(off as u32).to_be_bytes());
        out[e + 12..e + 16].copy_from_slice(&(img.len() as u32).to_be_bytes());
        out[e + 16..e + 20].copy_from_slice(&14u32.to_be_bytes());
        out[off..off + img.len()].copy_from_slice(img);
    }
    Ok(out)
}

/// The signed thin output at `path` becomes the fat file with the input's arm64 slice (see qt_plugin).
fn add_arm64_slice(path: &str, arm: &[u8]) -> Result<(), String> {
    let x86 = std::fs::read(path).map_err(|e| format!("{path}: {e}"))?;
    let fat = fat_with_arm64(&x86, arm)?;
    std::fs::write(path, fat).map_err(|e| format!("{path}: {e}"))?;
    eprintln!("m27aot: a Qt plugin: the input's arm64 slice is kept beside the x86_64 one (Qt checks its metadata there)");
    Ok(())
}

fn report_stamp() -> String {
    REPORT.lock().unwrap().as_ref().map(|r| r.rt_stamp.clone()).unwrap_or_default()
}

/// `--stamp`: the contents of `__ANATHEMA,__xlate`, which says the file is an m27aot translation and of what
fn xlate_stamp(backend: &str, input: &[u8], rt: &str) -> Vec<u8> {
    let h = codesign::sha256_hex(input);
    format!("m27aot {} backend={backend} rt={rt} input-sha256={h}\n\0", env!("CARGO_PKG_VERSION")).into_bytes()
}

/// callsites::boundary_calls for the imports that get the generic bridge: import name -> (calls, first call, what it shows).
/// A block in a register is no candidate for Swift and Objective-C, which pass what does not fit in registers by address
/// on both sides.
fn boundary_report(m: &macho::Macho, p: &cfg::Program) -> std::collections::BTreeMap<String, (usize, u64, callsites::Boundary)> {
    // M27AOT_BOUNDARY_ALL=1: the typed ones too (to see that an entry covers what the call shows)
    let all = std::env::var_os("M27AOT_BOUNDARY_ALL").is_some();
    let gen: Vec<bool> = m.imports.iter().map(|im| all || matches!(bridge::classify(&im.name), bridge::Kind::Generic)).collect();
    let mut out: std::collections::BTreeMap<String, (usize, u64, callsites::Boundary)> = Default::default();
    for (a, i, b) in callsites::boundary_calls(p, &|i| gen[i]) {
        let n = m.imports[i].name.trim_start_matches('_');
        if matches!(b, callsites::Boundary::Block { .. }) && (n.starts_with("$s") || n.starts_with("objc_")) {
            continue;
        }
        let e = out.entry(n.to_string()).or_insert((0, a, b));
        e.0 += 1;
    }
    out
}

/// `--dump-ents` / `--dump-ident` / `--arch` FILE: what 40-aot-portable.sh needs from `codesign -d` and `lipo -archs`.
/// `--dump-resolved` FILE lists the indirect calls and jumps the CFG pass resolved (address, import name or jump table).
/// `--dump-stack-args` / `--dump-packed-calls` FILE list arguments past the registers at the arm/x86 boundary, `--dump-fp-calls`
/// calls that may pass or return a struct of floating-point members, `--dump-variadic-sends` sends of variadic methods (argdump.rs).
/// Signature inspection accepts thin x86_64 build outputs as well as the ARM input slice.
/// The translator and CFG inspection still only accept ARM input.
fn dump_info(what: &str, path: &str) -> Result<(), String> {
    let data = std::fs::read(path).map_err(|e| format!("{path}: {e}"))?;
    if data.len() < 32 {
        return Err(format!("{path}: too short for a Mach-O"));
    }
    if what == "--arch" {
        let name = |ct: u32, st: u32| match (ct, st & 0xff_ffff) {
            (0x0100_0007, _) => "x86_64".to_string(),
            (0x0100_000c, 2) => "arm64e".to_string(),
            (0x0100_000c, _) => "arm64".to_string(),
            (c, _) => format!("cputype-{c:#x}"),
        };
        let be = |o: usize| u32::from_be_bytes(data[o..o + 4].try_into().unwrap());
        let le = |o: usize| u32::from_le_bytes(data[o..o + 4].try_into().unwrap());
        let archs: Vec<String> = if be(0) == 0xcafe_babe || be(0) == 0xcafe_babf {
            let esz = if be(0) == 0xcafe_babf { 32 } else { 20 };
            (0..be(4) as usize).map(|i| name(be(8 + i * esz), be(12 + i * esz))).collect()
        } else if le(0) == 0xfeed_facf {
            vec![name(le(4), le(8))]
        } else {
            return Err(format!("{path}: not a Mach-O"));
        };
        println!("{}", archs.join(" "));
        return Ok(());
    }
    if what == "--dump-async" {
        // the functions that may be Swift async ones and pop more than 8 bytes as x86_64 (Program::async_pop), then a count
        let m = macho::Macho::parse(data)?;
        let p = cfg::Program::build(&m);
        let mut starts: Vec<u64> = p.entry_of.keys().copied().collect();
        starts.sort();
        let (mut maybe, mut big) = (0, 0);
        for s in starts {
            let w = p.entry_word(&m.imports, s, 0);
            maybe += (w >> 32 & 1 == 0) as usize;
            if w >> 40 > 1 {
                big += 1;
                println!("{s:#x} {}", (w >> 40) * 8);
            }
        }
        println!("entries {} maybe-async {maybe} more-than-8 {big}", p.entry_of.len());
        return Ok(());
    }
    if what == "--dump-stack-args" {
        let m = macho::Macho::parse(data)?;
        let p = cfg::Program::build(&m);
        let l = argdump::stack_args(&m, &p, std::env::var_os("M27AOT_ALL_ENTRIES").is_some());
        l.iter().for_each(|e| println!("{e}"));
        println!("functions reading past x5: {}, with narrow or unaligned stack loads: {}", l.len(), l.iter().filter(|e| e.packed()).count());
        return Ok(());
    }
    if what == "--dump-blocks" {
        // block invoke functions and their signatures (objc::block_types); * marks those entered by signature
        let m = macho::Macho::parse(data)?;
        let p = cfg::Program::build(&m);
        let b = objc::block_types(&m, &|a| p.entry_of.contains_key(&a), &mut p.insns.iter().map(|(a, (_, i))| (*a, i)));
        for (inv, enc) in &b {
            println!("{inv:#x}{} {enc}", if objc::block_needs_typed(enc) { " *" } else { "" });
        }
        println!("blocks {}", b.len());
        return Ok(());
    }
    if what == "--dump-fp-calls" {
        // untyped C imports whose calls pass or take back what may be a struct of floating-point members;
        // M27AOT_FP_CALLS=NAME,NAME: every call of these, typed or not
        let m = macho::Macho::parse(data)?;
        let p = cfg::Program::build(&m);
        let names = std::env::var("M27AOT_FP_CALLS").unwrap_or_default();
        let names: Vec<&str> = names.split(',').filter(|n| !n.is_empty()).collect();
        let wanted = |i: usize| if names.is_empty() { bridge::is_generic(&m.imports[i].name) } else { names.contains(&m.imports[i].name.trim_start_matches('_')) };
        for (name, shapes) in argdump::fp_calls(&m, &p, &wanted, !names.is_empty()) {
            for (c, (n, a)) in shapes {
                println!("{name}\t{}\t{}\t{}\t{n}\t{a:#x}", c.gp, c.args, c.ret);
            }
        }
        return Ok(());
    }
    if what == "--dump-variadic-sends" {
        let m = macho::Macho::parse(data)?;
        let p = cfg::Program::build(&m);
        println!("selector\tsends with stack words\tlast one zero\twith a format\tsends\tfirst");
        for (s, v) in argdump::variadic_sends(&m, &p) {
            println!("{s}\t{}\t{}\t{}\t{}\t{}", v.stack, v.zero, v.format, v.all, v.first);
        }
        return Ok(());
    }
    if what == "--dump-packed-calls" {
        let m = macho::Macho::parse(data)?;
        let p = cfg::Program::build(&m);
        let l = argdump::packed_calls(&m, &p);
        l.iter().for_each(|(name, (n, first))| println!("{name}\t{n}\t{first}"));
        println!("imports called with packed stack arguments: {}", l.len());
        return Ok(());
    }
    if what == "--dump-swift-types" {
        // what a program imports, by its load commands: many a symbol table (NLIST_OUTOFSYNC) lacks names
        let m = macho::Macho::parse(data)?;
        for t in swift_sig::types_in(m.imports.iter().map(|i| i.name.as_str())) {
            println!("{t}");
        }
        return Ok(());
    }
    if what == "--dump-swift-calls" {
        // calls of Swift imports with arguments past the registers (swift_sig.rs): what the bridge does with them.
        // name: the mangled name says it all; calls: the call sites settle it; word: passed as before, layout unknown
        let m = macho::Macho::parse(data)?;
        let p = cfg::Program::build(&m);
        for (n, c) in callsites::swift_calls(&m, &p) {
            let mut st: Vec<_> = c.stores.iter().map(|s| (s.off, s.size)).collect();
            st.sort();
            let b = n.trim_start_matches('_');
            let table = swiftpk_db::SWIFT_PK.binary_search_by(|e| e.0.cmp(b)).is_ok();
            let (how, l) = match (&c.by_name, &c.all) {
                (swift_sig::Answer::Packed(_), swift_sig::Answer::Packed(l)) => ("name", format!("{l:?}")),
                (_, swift_sig::Answer::Packed(l)) => ("calls", format!("{l:?}")),
                (_, swift_sig::Answer::Open(u)) => ("word", format!("{u:?}")),
                _ => ("plain", String::new()),
            };
            // what the table read from the callee, if the answer here isn't the same
            let table = match (table, &c.all) {
                (true, swift_sig::Answer::Packed(l)) => {
                    let e = swiftpk_db::SWIFT_PK.iter().find(|e| e.0 == b).unwrap();
                    if e.1.iter().all(|x| l.contains(x)) { "+table" } else { "!table" }
                }
                (true, _) => "+table",
                _ => "",
            };
            println!("{how}{}\t{b}\t{}\t{:#x}\t{l}\t{st:?}", table, c.calls, c.first);
        }
        return Ok(());
    }
    if what == "--dump-boundary-calls" {
        // calls of imports without a typed bridge whose arguments look like more than the register mapping carries
        // (callsites::Boundary): one line per import, the calls, the first one's address and what it shows
        let m = macho::Macho::parse(data)?;
        let p = cfg::Program::build(&m);
        let r = boundary_report(&m, &p);
        for (n, (k, a, _)) in &r {
            println!("{k}\t{n}\t{a:#x} {:?}", callsites::boundary_at(&p, *a));
        }
        println!("untyped imports called with by-value-looking blocks or packed stack arguments: {}", r.len());
        return Ok(());
    }
    if what == "--dump-resolved" {
        let m = macho::Macho::parse(data)?;
        // every indirect call/jump the CFG pass resolved: an import name, or the targets of a jump table
        let p = cfg::Program::build(&m);
        let mut v: Vec<_> = p.resolved.iter().collect();
        v.sort_by_key(|(a, _)| **a);
        for (a, r) in v {
            match r {
                cfg::Resolved::Import(i) => println!("{a:x}\t{}", m.imports[*i].name),
                cfg::Resolved::Table(ts) => println!("{a:x}\ttable {}", ts.iter().map(|t| format!("{t:x}")).collect::<Vec<_>>().join(",")),
            }
        }
        return Ok(());
    }
    // Inspection is architecture-independent; do not send a translated x86_64 file
    // through the ARM instruction and fixup parser. Preserve ARM slice selection for FAT input.
    let data = if data[..4] == 0xfeed_facfu32.to_le_bytes() && data[4..8] == 0x0100_0007u32.to_le_bytes() {
        data
    } else {
        macho::Macho::parse(data)?.data
    };
    let id = codesign::read_identity(&data);
    if what == "--dump-ident" {
        println!("{}", id.ident.unwrap_or_default());
    } else if let Some(x) = id.ents_xml {
        use std::io::Write as _;
        std::io::stdout().write_all(&x[8..]).map_err(|e| e.to_string())?;
    }
    Ok(())
}


/// `M27AOT_TIMING=1`: wall and cpu seconds per stage (cpu of this process plus its waited children,
/// from /proc/self/stat on Linux), printed as `m27aot-time:` lines.
struct Timer { on: bool, t0: std::time::Instant, last: std::time::Instant, cpu: f64 }
fn proc_cpu() -> f64 {
    let s = std::fs::read_to_string("/proc/self/stat").unwrap_or_default();
    let rest = s.rsplit_once(')').map(|x| x.1).unwrap_or("");
    let f: Vec<f64> = rest.split_whitespace().map(|x| x.parse().unwrap_or(0.0)).collect();
    // fields after the comm: state=0, utime=11, stime=12, cutime=13, cstime=14 (clock ticks, 100/s)
    if f.len() > 14 { (f[11] + f[12] + f[13] + f[14]) / 100.0 } else { 0.0 }
}
impl Timer {
    fn new() -> Timer {
        let n = std::time::Instant::now();
        Timer { on: std::env::var_os("M27AOT_TIMING").is_some(), t0: n, last: n, cpu: proc_cpu() }
    }
    fn mark(&mut self, stage: &str) {
        if !self.on { return; }
        let n = std::time::Instant::now();
        let c = proc_cpu();
        eprintln!("m27aot-time: {stage} wall {:.3} cpu {:.2} total {:.3}", (n - self.last).as_secs_f64(), c - self.cpu, (n - self.t0).as_secs_f64());
        self.last = n;
        self.cpu = c;
    }
}

/// Exit codes of a translation: 0 the output is complete; 2 the input is not something m27aot translates (not arm64,
/// encrypted, an odd file type); 3 the translation failed; 4 out of memory or disk. Other modes exit 1 on error.
static EXIT_CLASS: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(1);
/// What `--report FILE` writes (JSON), filled in as the run goes
#[derive(Default)]
struct Report {
    backend: String,
    input: String,
    output: String,
    units: usize,
    units_to_c: usize,
    instructions: usize,
    unsupported: Vec<(String, usize)>,
    rt_stamp: String,
}
static REPORT: std::sync::Mutex<Option<Report>> = std::sync::Mutex::new(None);
/// `--progress`: `progress done/total` lines on stderr while units are compiled
pub static PROGRESS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn report_set(f: impl FnOnce(&mut Report)) {
    let mut r = REPORT.lock().unwrap();
    f(r.get_or_insert_with(Report::default));
}

fn json_str(s: &str) -> String {
    let mut o = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            c if (c as u32) < 0x20 => o.push_str(&format!("\\u{:04x}", c as u32)),
            c => o.push(c),
        }
    }
    o.push('"');
    o
}

fn write_report(path: &str, code: i32, message: Option<&str>) {
    let r = REPORT.lock().unwrap();
    let d = Report::default();
    let r = r.as_ref().unwrap_or(&d);
    let uns: Vec<String> = r.unsupported.iter().map(|(k, n)| format!("{}: {n}", json_str(k))).collect();
    let txt = format!(
        "{{\"ok\": {}, \"exit_code\": {code}, \"backend\": {}, \"input\": {}, \"output\": {}, \"units\": {}, \"units_to_c\": {}, \"instructions\": {}, \"unsupported_as_traps\": {{{}}}, \"rt_stamp\": {}, \"message\": {}}}\n",
        code == 0,
        json_str(&r.backend),
        json_str(&r.input),
        json_str(&r.output),
        r.units,
        r.units_to_c,
        r.instructions,
        uns.join(", "),
        json_str(&r.rt_stamp),
        message.map(json_str).unwrap_or_else(|| "null".into())
    );
    let _ = std::fs::write(path, txt);
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let report = args.iter().position(|a| a == "--report").and_then(|i| args.get(i + 1).cloned());
    match real_main() {
        Ok(()) => {
            if let Some(f) = report {
                write_report(&f, 0, None);
            }
        }
        Err(e) => {
            eprintln!("m27aot: error: {e}");
            let l = e.to_lowercase();
            let mut code = EXIT_CLASS.load(std::sync::atomic::Ordering::SeqCst);
            if code != 1 && (l.contains("no space left") || l.contains("os error 28") || l.contains("cannot allocate memory") || l.contains("out of memory") || l.contains("disk quota")) {
                code = 4;
            }
            if let Some(f) = report {
                write_report(&f, code, Some(&e));
            }
            std::process::exit(code);
        }
    }
}

fn real_main() -> Result<(), String> {
    let args: Vec<String> = std::env::args().collect();
    let mut input = None;
    let mut output = None;
    let mut work = None;
    let mut ents = None;
    let mut jobs = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4);
    let mut opt = "-O2".to_string();
    // M27AOT_BACKEND=cranelift picks the backend for callers that cannot pass --backend (anathema-core)
    let mut backend = std::env::var("M27AOT_BACKEND").unwrap_or_else(|_| "c".to_string());
    let mut portable = cfg!(not(target_os = "macos")) || std::env::var_os("M27AOT_PORTABLE").is_some();
    let (mut no_sign, mut rust_sign_flag, mut linker_signed) = (false, false, false);
    // copy the original's requirements set (its designated requirement): only for builds with a trust cache, which the
    // r273 pipeline says with M27AOT_KEEP_REQS=1 (the codesign shim and anathema-core pass the environment through)
    let mut keep_reqs = std::env::var("M27AOT_KEEP_REQS").is_ok_and(|v| v == "1");
    let mut sdkfree = cfg!(not(target_os = "macos")) || std::env::var_os("M27AOT_SDKFREE").is_some();
    let mut dump: Option<(String, String)> = None;
    let mut stamp = false;
    let mut name_arg: Option<String> = None;
    let (mut rt_objs, mut build_rt_dir, mut sign_only, mut ident_arg) = (None, None, None, None);
    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "-o" => {
                output = Some(args[i + 1].clone());
                i += 1
            }
            "--work" => {
                work = Some(args[i + 1].clone());
                i += 1
            }
            "--entitlements" => {
                ents = Some(args[i + 1].clone());
                i += 1
            }
            "--jobs" => {
                jobs = args[i + 1].parse().unwrap();
                i += 1
            }
            "--portable" => portable = true,
            "--no-sign" => no_sign = true,
            "--sdkfree" => sdkfree = true,
            "--rust-sign" => rust_sign_flag = true,
            "--linker-signed" => linker_signed = true,
            "--keep-requirements" => keep_reqs = true,
            "--rt-objs" => {
                rt_objs = Some(args[i + 1].clone());
                i += 1
            }
            "--build-rt" => {
                build_rt_dir = Some(args[i + 1].clone());
                i += 1
            }
            "--dump-ents" | "--dump-ident" | "--arch" | "--dump-resolved" | "--dump-async" | "--dump-stack-args" | "--dump-packed-calls" | "--dump-blocks" | "--dump-boundary-calls" | "--dump-swift-calls" | "--dump-swift-types" | "--dump-fp-calls" | "--dump-variadic-sends" => {
                dump = Some((args[i].clone(), args[i + 1].clone()));
                i += 1
            }
            "--sign" => {
                sign_only = Some(args[i + 1].clone());
                i += 1
            }
            "--report" => i += 1,
            "--progress" => PROGRESS.store(true, std::sync::atomic::Ordering::SeqCst),
            "--stamp" => stamp = true,
            "--ident" => {
                ident_arg = Some(args[i + 1].clone());
                i += 1
            }
            // the backends this build has, one a line: callers check for cranelift before hours of work
            "--backends" => {
                println!("c");
                if cfg!(feature = "cranelift") {
                    println!("cranelift");
                }
                return Ok(());
            }
            "--check-rt" => return rtsyms::check(Path::new(args.get(i + 1).ok_or("--check-rt needs a folder")?)),
            "--backend" => {
                backend = args[i + 1].clone();
                i += 1
            }
            // the program's name for logs and the runtime's messages (anathema-core passes it: its inputs are blobs)
            "--name" => {
                name_arg = Some(args[i + 1].clone());
                i += 1
            }
            "--opt" => {
                opt = args[i + 1].clone();
                i += 1
            }
            a if a.starts_with('-') && a.len() > 1 => return Err(format!("unknown option {a}")),
            a => {
                if let Some(first) = &input {
                    return Err(format!("two inputs: {first} and {a}"));
                }
                input = Some(a.to_string())
            }
        }
        i += 1;
    }
    if let Some((what, f)) = dump {
        return dump_info(&what, &f);
    }
    if let Some(d) = build_rt_dir {
        return build_rt(&d, &opt, jobs, sdkfree);
    }
    if let Some(f) = sign_only {
        let fallback = Path::new(&f).file_name().unwrap().to_string_lossy().into_owned();
        return rust_sign(&f, &fallback, ident_arg, ents.as_deref(), None, linker_signed, keep_reqs);
    }
    // the Cranelift backend needs no Apple tools: on macOS too it merges, links and signs by itself (a translation
    // inside the guest, where there is no Xcode)
    if backend.starts_with("cranelift") {
        portable = true;
    }
    // M27AOT_CL_VMEM=1 was a Cranelift mode with vector registers kept in cpu_t. It made wrong code (call-free units
    // wrote the vector registers they had on entry back over the ones they had stored), and programs built with it drew
    // nothing (the beta1 gate's black desktop). It is gone; a recipe that still sets it fails here instead of quietly
    // getting the other mode.
    if std::env::var_os("M27AOT_CL_VMEM").is_some() {
        return Err("VMEM mode was removed: it drew nothing (stale vector writes); unset M27AOT_CL_VMEM".into());
    }
    let input = input.ok_or("no input")?;
    let output = output.ok_or("no -o")?;
    EXIT_CLASS.store(3, std::sync::atomic::Ordering::SeqCst);
    report_set(|r| {
        r.backend = backend.clone();
        r.input = input.clone();
        r.output = output.clone();
    });
    // the program's own name (logs, /usr/local/aot/watch.NAME): the input file's, unless the input is stored under
    // another name (a content blob on a Windows build host)
    let name = name_arg.unwrap_or_else(|| Path::new(&input).file_name().unwrap().to_string_lossy().into_owned());
    let work = PathBuf::from(work.unwrap_or_else(|| format!("work/{name}")));
    std::fs::create_dir_all(&work).map_err(|e| e.to_string())?;
    let rtdir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("rt");

    let mut tm = Timer::new();
    let data = std::fs::read(&input).map_err(|e| format!("{input}: {e}"))?;
    // an input m27aot cannot take (not arm64, encrypted, an odd file type) exits 2, not 3
    let mut m = macho::Macho::parse(data).map_err(|e| {
        EXIT_CLASS.store(2, std::sync::atomic::Ordering::SeqCst);
        e
    })?;
    if m.encrypted {
        EXIT_CLASS.store(2, std::sync::atomic::Ordering::SeqCst);
        return Err(format!("{input}: encrypted (LC_ENCRYPTION_INFO_64 with cryptid set)"));
    }
    match progfix::apply(codesign::read_identity(&m.data).ident.as_deref(), &mut m.data) {
        Ok(0) => {}
        Ok(n) => eprintln!("m27aot: {name}: {n} change(s) to its code (progfix.rs)"),
        Err(e) => eprintln!("m27aot: warning: {e} (progfix.rs)"),
    }
    tm.mark("parse");
    eprintln!(
        "m27aot: {name}: {} segments, {} function starts, {} fixups, {} imports",
        m.segs.len(),
        m.func_starts.len(),
        m.fixups.len(),
        m.imports.len()
    );
    // before lifting: which C++ imports take strings depends on the classes the imports show
    bridge::note_imports(m.imports.iter().map(|i| i.name.as_str()));
    let strs: Vec<&str> = m.imports.iter().map(|i| i.name.as_str()).filter(|n| bridge::string_sig(n).is_some()).collect();
    if !strs.is_empty() {
        eprintln!("m27aot: {} imports take or return std::string, converted between the arm and x86_64 layouts: {strs:?}", strs.len());
    }
    let p = cfg::Program::build(&m);
    tm.mark("cfg");
    let mut open = 0;
    for (n, c) in callsites::swift_calls(&m, &p) {
        bridge::note_swift(&n, &c.all);
        open += matches!(c.all, swift_sig::Answer::Open(_)) as usize;
    }
    if open > 0 {
        eprintln!("m27aot: {open} Swift imports may take stack arguments of unknown layout, copied word by word (--dump-swift-calls lists them)");
    }
    if p.go {
        eprintln!(
            "m27aot: a Go program: {} pcs can be resumed (calls and their return sites: saved pcs, goroutine switches), GODEBUG=asyncpreemptoff=1 unless set",
            p.resume.iter().map(Vec::len).sum::<usize>()
        );
    }
    eprintln!(
        "m27aot: {} instructions, {} starts, {} units, {} resolved indirect, {} tiny",
        p.insns.len(),
        p.starts.len(),
        p.units.len(),
        p.resolved.len(),
        p.tiny.len()
    );
    let lost = p.unresolved_tables();
    if !lost.is_empty() {
        eprintln!("m27aot: warning: {} jump tables are not followed (first {:x?}): the program stops there", lost.len(), &lost[..lost.len().min(6)]);
    }

    // Which entries get a jump to their translation, and where code takes the address of one that cannot.
    let patch: Vec<(u64, u64)> = p
        .starts
        .iter()
        .map(|&s| {
            let end = p.code.iter().find(|c| c.0 <= s && s < c.1).map(|c| c.1).unwrap_or(s);
            let next = p.starts.range(s + 1..).next().copied().unwrap_or(end).min(end);
            // the bytes up to the next data-in-code range only (a jump table may follow)
            let next = p.data.iter().filter(|d| d.0 > s).map(|d| d.0).min().unwrap_or(next).min(next);
            (s, next - s)
        })
        .collect();
    let plan = entries::plan(&patch, &p.data);
    let refs = entries::code_refs(&p, &plan.noroom);
    let nsites = refs.sites.len();
    if !refs.untracked.is_empty() {
        eprintln!(
            "m27aot: warning: {} places use the page of an entry without room for a jmp in a way that is not followed (first {:x?}); a pointer to such an entry from there traps into its translation at run time",
            refs.untracked.len(),
            refs.untracked.iter().take(8).collect::<Vec<_>>()
        );
    }
    // typed entries: ObjC methods whose signature the register mapping can't carry
    let mut mtypes = objc::method_types(&m);
    // M27AOT_OBJC_LOG=1: the typed methods that only the method-list scan finds (no class or category names them)
    if std::env::var_os("M27AOT_OBJC_LOG").is_some() {
        let named = objc::named_method_types(&m);
        for (imp, enc, sel) in objc::unnamed_method_lists(&m) {
            if !named.contains_key(&imp) && objc::needs_typed(&enc) {
                eprintln!("m27aot-objc: {imp:#x} {sel} {enc}");
            }
        }
    }
    let nmeth = mtypes.len();
    // block invoke functions with a signature whose struct arguments the register mapping can't carry
    let blocks = objc::block_types(&m, &|a| p.entry_of.contains_key(&a), &mut p.insns.iter().map(|(a, (_, i))| (*a, i)));
    let nblk = blocks.values().filter(|e| objc::block_needs_typed(e)).count();
    for (inv, enc) in blocks {
        if objc::block_needs_typed(&enc) {
            mtypes.entry(inv).or_insert(enc);
        }
    }
    let typed = |s: &u64| mtypes.get(s).is_some_and(|enc| objc::needs_typed(enc));

    // Lift.
    let mut lf = lift::Lifter::new(&m, &p);
    lf.hints = callsites::scan(&p, &|i| bridge::reg_arg(&m.imports[i].name).is_some());
    lf.wide = callsites::wide_calls(&p, bridge::STACK_WORDS, &|i| bridge::may_be_wide(&m.imports[i].name), &|i| swift_sig::stack_words(&m.imports[i].name).1);
    let cut = callsites::cut_calls(&p, &|i, a| bridge::words_given(i.map(|i| m.imports[i].name.as_str()), lf.wide.get(&a).copied()), &|i| swift_sig::stack_words(&m.imports[i].name));
    for (a, i, n, g) in &cut {
        let to = i.map_or("a function pointer", |i| m.imports[i].name.as_str());
        eprintln!("m27aot: warning: the call at {a:#x} to {to} has {n} words of stack arguments, but an x86_64 callee gets {g}");
    }
    // M27AOT_SRET_LOG=1: which rule gave each call its struct-return hint
    if std::env::var_os("M27AOT_SRET_LOG").is_some() {
        for (a, i, why) in callsites::sret_reasons(&p, &|i| bridge::reg_arg(&m.imports[i].name).is_some()) {
            let n = &m.imports[i].name;
            // bridge::may_sret drops the hint for Swift (x8 goes on in rax), objc_ and the runtime calls that take no result address
            let used = if bridge::may_sret(n) { "" } else { " [not used for this import]" };
            eprintln!("m27aot-sret: {a:#x} {n}: {why}{used}");
        }
    }
    let mut decls = String::from("#include \"aot.h\"\n");
    for t in refs.sites.values().collect::<std::collections::BTreeSet<_>>() {
        if plan.noroom.contains(t) {
            let k = if typed(t) { 'T' } else { 'E' };
            let _ = writeln!(decls, "extern __attribute__((visibility(\"hidden\"))) char S_{t:x}[] __asm__(\"_{k}_{t:x}\");");
        }
    }
    lf.noroom = plan.noroom.clone();
    lf.refs = refs;
    // The Cranelift backend takes every unit it can; the rest goes through C as usual.
    let mut c_units: Vec<usize> = (0..p.units.len()).collect();
    let mut extra_objs: Vec<PathBuf> = vec![];
    match backend.as_str() {
        "c" => {}
        #[cfg(feature = "cranelift")]
        "cranelift" | "cranelift-stats" => {
            let o = clif::build(&m, &p, jobs, &lf, &typed)?;
            let mut why: Vec<_> = o.why.iter().collect();
            why.sort_by(|a, b| b.1.cmp(a.1));
            eprintln!(
                "m27aot: cranelift: {} of {} units ({} of {} instructions), {} units to C; why: {:?}",
                p.units.len() - o.fallback.len(),
                p.units.len(),
                o.insns_done,
                o.insns_done + o.insns_fallback,
                o.fallback.len(),
                why.iter().take(12).collect::<Vec<_>>()
            );
            if backend == "cranelift-stats" {
                tm.mark("cranelift");
                eprintln!("m27aot: cranelift-stats: object {} bytes", o.obj.len());
                return Ok(());
            }
            let f = work.join("clif.o");
            std::fs::write(&f, &o.obj).map_err(|e| e.to_string())?;
            extra_objs.push(f);
            c_units = o.fallback;
            lf.used_imports.extend(o.used_imports.iter().copied());
            lf.hinted.extend(o.hinted.iter().copied());
            tm.mark("cranelift");
        }
        b => return Err(format!("unknown backend {b} (this m27aot has: c{})", if cfg!(feature = "cranelift") { ", cranelift" } else { "" })),
    }

    for u in &p.units {
        let _ = writeln!(decls, "void U_{:x}(cpu_t *restrict c, u32 e);", u.entries[0]);
    }
    let mut files: Vec<PathBuf> = vec![];
    let per_file = 400usize;
    let mut chunk = String::new();
    let mut nin = 0usize;
    let mut fidx = 0usize;
    let flush = |chunk: &mut String, fidx: &mut usize, files: &mut Vec<PathBuf>| -> Result<(), String> {
        if chunk.is_empty() {
            return Ok(());
        }
        let path = work.join(format!("lift{:04}.c", fidx));
        std::fs::write(&path, format!("#include \"decls.h\"\n{chunk}")).map_err(|e| e.to_string())?;
        files.push(path);
        chunk.clear();
        *fidx += 1;
        Ok(())
    };
    for u in c_units.iter().map(|&k| &p.units[k]) {
        lf.lift_unit(u, &mut chunk);
        nin += u.addrs.len();
        if nin > per_file * 40 {
            flush(&mut chunk, &mut fidx, &mut files)?;
            nin = 0;
        }
    }
    flush(&mut chunk, &mut fidx, &mut files)?;
    tm.mark("lift");
    if !lf.dead_unsup.is_empty() {
        eprintln!("m27aot: unreachable words that do not decode (data in __text): {:?}", lf.dead_unsup);
    }
    if !lf.unsup.is_empty() {
        eprintln!("m27aot: unsupported instruction kinds (lifted as traps): {:?}", lf.unsup);
    }
    {
        let (nunits, nc, ninsns) = (p.units.len(), c_units.len(), p.insns.len());
        let uns: Vec<(String, usize)> = lf.unsup.iter().map(|(k, v)| (k.clone(), *v)).collect();
        report_set(|r| {
            r.units = nunits;
            r.units_to_c = nc;
            r.instructions = ninsns;
            r.unsupported = uns;
        });
    }
    // bridges
    let imps: Vec<(usize, String)> = lf.used_imports.iter().map(|&i| (i, m.imports[i].name.clone())).collect();
    for (i, _) in &imps {
        let _ = writeln!(decls, "void B_{i}(cpu_t *c);");
    }
    let hinted: Vec<(usize, String, bridge::Extra)> = lf.hinted.iter().map(|&(i, x)| (i, m.imports[i].name.clone(), x)).collect();
    for (i, name, x) in &hinted {
        let _ = writeln!(decls, "void {}(cpu_t *c);", x.bridge(*i));
        if !name.starts_with("__Z") {
            let what = match (x.sret, x.va_list) {
                (_, Some(k)) => format!("argument {k} is a va_list"),
                _ => "returns a struct in memory".into(),
            };
            eprintln!("m27aot: {name}: {what} (no table entry; seen at its call)");
        }
    }
    // not converted, so said: the caller hands over the address of its own stack arguments, and nothing knows the callee
    let odd: std::collections::BTreeSet<(&str, u8)> = lf
        .hints
        .iter()
        .filter_map(|(&pc, h)| h.va_list.and_then(|k| callsites::callee(&p, pc).map(|i| (m.imports[i].name.as_str(), k))))
        .filter(|&(n, _)| bridge::is_generic(n) && !callsites::named_for_va_list(n))
        .collect();
    if !odd.is_empty() {
        eprintln!("m27aot: note: these get the address of their caller's stack arguments, like a va_list would be; passed on as it is (import, argument): {odd:?}");
    }
    std::fs::write(work.join("decls.h"), &decls).map_err(|e| e.to_string())?;
    let icsig = bridge::icsig_entries(&m);
    let (mut bs, mut bc) = bridge::emit(&imps);
    bc.push_str(&bridge::icsig_table(&icsig));
    let all_names: Vec<&str> = m.imports.iter().map(|i| i.name.as_str()).collect();
    let (rs, rc) = bridge::emit_regarg(&all_names);
    bs.push_str(&rs);
    bc.push_str(&rc);
    bc.push_str(&bridge::emit_hinted(&hinted));
    std::fs::write(work.join("bridges.s"), bs).map_err(|e| e.to_string())?;
    std::fs::write(work.join("vbridges.c"), bc).map_err(|e| e.to_string())?;
    files.push(work.join("vbridges.c"));
    // function table + entry stubs
    let mut ft = String::from("#include \"decls.h\"\ntypedef struct { u64 off; void (*fn)(cpu_t *, u32); u64 entry; } aot_fent;\n");
    let mut ents_s = String::from("\t.intel_syntax noprefix\n\t.text\n\t.globl _aot_stubs_lo\n\t.p2align 3\n_aot_stubs_lo:\n");
    let mut starts: Vec<(u64, usize, usize)> = p.entry_of.iter().map(|(&s, &(u, e))| (s, u, e)).collect();
    starts.sort();
    // where native Swift code hands values over (rt/aot_swhook.c)
    let mut doors = swiftdoors::find(&m, |f| p.entry_of.contains_key(&f) && !typed(&f));
    // whose address the code computes, to hand it to somebody
    for f in entries::code_refs(&p, &doors.functions()).sites.into_values().collect::<BTreeSet<u64>>() {
        doors.share(f);
    }
    let redirect = doors.redirect();
    eprintln!("m27aot: {} swift functions convert values for native callers; {} pointers lead to a second entry of a shared one", doors.len(), redirect.len());
    let door_table = doors.table();
    let _ = writeln!(ft, "__attribute__((visibility(\"hidden\"))) const u64 aot_swdoors[] = {{ {} 0 }};", door_table.iter().map(|v| format!("{v:#x}, ")).collect::<String>());
    let _ = writeln!(ft, "__attribute__((visibility(\"hidden\"))) const aot_fent aot_ftab[] = {{");
    let (mut nplain, mut nbig) = (0, 0);
    for &(s, u, e) in &starts {
        let first = p.units[u].entries[0];
        let _ = writeln!(ft, "  {{ 0x{:x}, U_{first:x}, {e} }},", s - m.base);
        // bit 32 of the entry word: the function is not async, so aot_enter returns with a plain `ret` whatever
        // follows the caller's call (see Program::returns_plainly)
        let ew = p.entry_word(&m.imports, s, e) | doors.word(s);
        nplain += (ew >> 32 & 1) as usize;
        nbig += (ew >> 40 & 0xff > 1) as usize;
        let _ = writeln!(
            ents_s,
            "\t.globl _E_{s:x}\n\t.p2align 3\n_E_{s:x}:\n\tlea r11, [rip + _U_{first:x}]\n\tmov r10, {ew}\n\tjmp _aot_enter"
        );
        if let Some(d) = doors.second(s) {
            let w = ew | d;
            let _ = writeln!(ents_s, "\t.globl _D_{s:x}\n\t.p2align 3\n_D_{s:x}:\n\tlea r11, [rip + _U_{first:x}]\n\tmov r10, {w}\n\tjmp _aot_enter");
        }
    }
    eprintln!("m27aot: {} entries, {nplain} return plainly, {nbig} async ones pop more than 8 bytes", starts.len());
    let _ = writeln!(ft, "}};");
    let mut ntyped = 0;
    for &(s, u, e) in starts.iter().filter(|e| typed(&e.0)) {
        let enc = &mtypes[&s];
        let first = p.units[u].entries[0];
        let esc: String = enc.chars().flat_map(|c| match c {
            '"' => vec!['\\', '"'],
            '\\' => vec!['\\', '\\'],
            c => vec![c],
        }).collect();
        let _ = writeln!(
            ents_s,
            "\t.section __DATA,__data\n\t.p2align 3\n_TE_{s:x}:\n\t.quad _U_{first:x}\n\t.quad {e}\n\t.quad L_enc_{s:x}\n\t.quad 0\n\t.section __TEXT,__cstring\nL_enc_{s:x}:\n\t.asciz \"{esc}\"\n\t.text\n\t.globl _T_{s:x}\n\t.p2align 3\n_T_{s:x}:\n\tlea r11, [rip + _TE_{s:x}]\n\tjmp _aot_enter_typed"
        );
        ntyped += 1;
    }
    eprintln!("m27aot: {nmeth} objc methods and {nblk} blocks with struct arguments, {ntyped} entered by signature");
    // the entries without room for the runtime's SIGILL handler: image offset, stub
    let _ = writeln!(ents_s, "\t.globl _aot_stubs_hi\n_aot_stubs_hi:\n\t.section __TEXT,__const\n\t.p2align 2\n\t.globl _aot_noroom\n_aot_noroom:");
    for s in &plan.noroom {
        let k = if typed(s) { 'T' } else { 'E' };
        let _ = writeln!(ents_s, "\t.long 0x{:x}\n\t.long _{k}_{s:x} - _aot_stubs_lo", s - m.base);
    }
    let _ = writeln!(ents_s, "\t.long 0\n\t.long 0\n\t.globl _aot_nnoroom\n_aot_nnoroom:\n\t.long {}", plan.noroom.len());
    let lo = p.code.iter().map(|c| c.0).min().unwrap_or(m.base) - m.base;
    let hi = p.code.iter().map(|c| c.1).max().unwrap_or(m.base) - m.base;
    let _ = writeln!(ft, "__attribute__((visibility(\"hidden\"))) const u64 aot_nftab = {};", starts.len());
    let _ = writeln!(ft, "__attribute__((visibility(\"hidden\"))) const u64 aot_code_lo = 0x{lo:x};");
    let _ = writeln!(ft, "__attribute__((visibility(\"hidden\"))) const u64 aot_code_hi = 0x{hi:x};");
    let _ = writeln!(ft, "__attribute__((visibility(\"hidden\"))) const char aot_name[] = \"{name}\";");
    // the arm exception tables, for rt/aot_eh.c: the linker drops their section headers (they must not be
    // taken for x86 unwind info) but the bytes stay mapped. {{offset from the image base, size}}
    let (uw, fr) = (p.eh.unwind_info, p.eh.eh_frame);
    let _ = writeln!(
        ft,
        "__attribute__((visibility(\"hidden\"))) const u64 aot_eh_sect[4] = {{ 0x{:x}, 0x{:x}, 0x{:x}, 0x{:x} }};",
        uw.0, uw.1, fr.0, fr.1
    );
    // the thread-local variable descriptors, for aot_icall (rt/aot_rt.c): {{offset from the image base, end}}
    let tlv = m.tlv_descriptors();
    let _ = writeln!(ft, "__attribute__((visibility(\"hidden\"))) const u64 aot_tlv_sect[2] = {{ 0x{:x}, 0x{:x} }};", tlv[0], tlv[1]);
    let _ = writeln!(ft, "typedef struct {{ const char *sel; u8 fixed, fmt, kind; }} varsel;");
    let _ = writeln!(ft, "__attribute__((visibility(\"hidden\"))) const varsel aot_variadic_sel[] = {{");
    let vsel = objc_variadic_table();
    for (sel, n, f, k) in &vsel {
        let _ = writeln!(ft, "  {{ \"{sel}\", {n}, {f}, {k} }},");
    }
    let _ = writeln!(ft, "}};");
    let _ = writeln!(ft, "__attribute__((visibility(\"hidden\"))) const u64 aot_nvariadic_sel = {};", vsel.len());
    std::fs::write(work.join("ftab.c"), ft).map_err(|e| e.to_string())?;
    std::fs::write(work.join("entries.s"), ents_s).map_err(|e| e.to_string())?;
    files.push(work.join("ftab.c"));
    files.push(work.join("entries.s"));
    files.push(work.join("bridges.s"));
    // the converter of Swift values, for calls in either direction
    let need_layouts = doors.len() > 0 || m.imports.iter().any(|i| swiftxi::next_call(&i.name).is_some());
    if !portable {
        files.push(rtdir.join("aot_rt.c"));
        files.push(rtdir.join("aot_abi.c"));
        files.push(rtdir.join("aot_eh.c"));
        files.push(rtdir.join("aot_x86.s"));
        if need_layouts {
            files.push(rtdir.join("aot_swlayout.c"));
            files.push(rtdir.join("aot_swhook.c"));
        }
    }
    // arm64 libc++ strings use the alternate layout; give binaries that call libc++'s string
    // members definitions with that layout (rt/aot_cxx.cpp)
    let need_cxx = m.imports.iter().any(|i| {
        let n = &i.name;
        n.starts_with("__ZNSt3__1") || n.starts_with("__ZNKSt3__1") || n.starts_with("__ZTVNSt3__1") || n.starts_with("__ZTTNSt3__1")
    } && ([
        "basic_string", "stringbuf", "stringstream", "to_string", "to_wstring", "getline", "_category", "filesystem", "6locale4name",
        "system_error", "7messageEv", "8ios_base7failureC",
    ].iter().any(|k| i.name.contains(k))
        // the stream operators for long double (a double on arm64)
        || i.name.ends_with("lsEe") || i.name.ends_with("rsERe")));
    if need_cxx && !portable {
        files.push(rtdir.join("aot_cxx.cpp"));
    }
    // SpatialPreview is in the arm64 dyld cache only: a program that imports it gets rt/aot_spatial.s's types
    let need_spatial = m.imports.iter().any(|i| i.name.starts_with("_$s14SpatialPreview"));
    if need_spatial && !portable {
        files.push(rtdir.join("aot_spatial.s"));
    }
    let mut inc_dir = rtdir.clone();
    // a missing compiler only matters if something is left to compile (the Cranelift backend needs none)
    let mut cc_missing = None;
    let portable_cc = if portable {
        match find_cc() {
            Ok(c) => Some(c),
            Err(e) if backend == "cranelift" => {
                cc_missing = Some(e);
                None
            }
            Err(e) => return Err(e),
        }
    } else {
        None
    };
    let mut rt_prebuilt: Vec<PathBuf> = vec![];
    if portable {
        // --rt-objs, else M27AOT_RT_OBJS, else rt/ beside this program (an installed m27aot), else the source tree's prebuilt/
        let beside = std::env::current_exe().ok().and_then(|e| e.parent().map(|d| d.join("rt"))).filter(|d| d.join("aot_rt.c.o").is_file());
        let dir = PathBuf::from(
            rt_objs
                .or_else(|| std::env::var("M27AOT_RT_OBJS").ok())
                .or_else(|| beside.map(|d| d.to_string_lossy().into_owned()))
                .unwrap_or_else(|| rtdir.join("prebuilt").to_string_lossy().into_owned()),
        );
        let stamp_txt = std::fs::read_to_string(dir.join("rt.stamp")).unwrap_or_default();
        report_set(|r| r.rt_stamp = stamp_txt.trim().to_string());
        inc_dir = resolve_inc_dir(Some(&dir), &rtdir)?;
        for f in RT_FILES {
            if (f == "aot_cxx.cpp" && !need_cxx) || (f == "aot_spatial.s" && !need_spatial) || (matches!(f, "aot_swlayout.c" | "aot_swhook.c") && !need_layouts) {
                continue;
            }
            let o = dir.join(format!("{f}.o"));
            if !o.exists() {
                return Err(format!("{}: missing prebuilt runtime object (build with `m27aot --build-rt {}` on macOS)", o.display(), dir.display()));
            }
            rt_prebuilt.push(o);
        }
        if rtdir.join("aot_rt.c").exists() {
            if let Ok(st) = std::fs::read_to_string(dir.join("rt.stamp")) {
                if st.trim() != rt_stamp(&rtdir) {
                    eprintln!("m27aot: warning: prebuilt runtime in {} is older than rt/ (rebuild with --build-rt)", dir.display());
                }
            }
        }
    }

    // The Cranelift backend with every unit lifted needs no C compiler: the glue is made here instead of the C and asm
    // text above (which stays written, for comparison). M27AOT_CL_CGLUE=1 keeps clang for the glue.
    #[cfg(feature = "cranelift")]
    if backend == "cranelift" && c_units.is_empty() && std::env::var_os("M27AOT_CL_CGLUE").is_none() {
        // M27AOT_CL_GLUE=N: only these parts here (1 entries, 2 tables, 4 bridges), the rest from the C glue
        let parts: u8 = std::env::var("M27AOT_CL_GLUE").ok().and_then(|v| v.parse().ok()).unwrap_or(7);
        let mut g = glue::In {
            parts,
            base: m.base,
            entries: starts
                .iter()
                .map(|&(s, u, e)| glue::Entry {
                    start: s,
                    first: p.units[u].entries[0],
                    word: p.entry_word(&m.imports, s, e) | doors.word(s),
                    door: doors.second(s).map(|d| p.entry_word(&m.imports, s, e) | d),
                    typed: if typed(&s) { Some(mtypes[&s].clone()) } else { None },
                })
                .collect(),
            noroom: plan.noroom.iter().copied().collect(),
            code_lo: lo,
            code_hi: hi,
            name: &name,
            eh_sect: [uw.0, uw.1, fr.0, fr.1],
            tlv_sect: m.tlv_descriptors(),
            swdoors: door_table.clone(),
            variadic_sel: vsel.clone(),
            targets: vec![],
            generic: vec![],
            setjmp: vec![],
            stret: vec![],
            fatal: vec![],
            csig: vec![],
            swiftpk: vec![],
            valist: vec![],
            regarg: vec![],
            icsig,
        };
        let bo = if parts & 4 != 0 { Some(clif::bridges(&imps, &hinted, &all_names, &mut g)?) } else { None };
        let go = glue::emit(&g)?;
        for (f, b) in [("bridges.o", bo.as_ref()), ("glue.o", Some(&go))] {
            let Some(b) = b else { continue };
            let f = work.join(f);
            std::fs::write(&f, b).map_err(|e| e.to_string())?;
            extra_objs.push(f);
        }
        files.retain(|f| {
            let n = f.file_name().unwrap().to_string_lossy();
            (n == "entries.s" && parts & 1 == 0) || (n == "ftab.c" && parts & 2 == 0) || ((n == "vbridges.c" || n == "bridges.s") && parts & 4 == 0)
        });
        eprintln!("m27aot: glue made without a C compiler ({} bridges, {} generic)", imps.len() + hinted.len() - g.generic.len(), g.generic.len());
    }
    if let (Some(e), false) = (&cc_missing, files.is_empty()) {
        return Err(e.clone());
    }
    tm.mark("gen");
    // Compile in parallel.
    eprintln!("m27aot: compiling {} files with {jobs} jobs", files.len());
    let objs: Vec<PathBuf> = files.iter().map(|f| work.join(format!("{}.o", f.file_name().unwrap().to_string_lossy()))).collect();
    let next = std::sync::atomic::AtomicUsize::new(0);
    let errs = std::sync::Mutex::new(vec![]);
    std::thread::scope(|sc| {
        for _ in 0..jobs {
            sc.spawn(|| loop {
                let k = next.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                if k >= files.len() {
                    break;
                }
                let mut cmd = match &portable_cc {
                    Some((cc, inc)) => cc_command(cc, &files[k], &objs[k], &opt, &inc_dir, &work, Some(inc)),
                    None => cc_command("clang", &files[k], &objs[k], &opt, &rtdir, &work, None),
                };
                let st = std::time::Instant::now();
                if let Err(e) = run(&mut cmd) {
                    errs.lock().unwrap().push(e);
                }
                if tm.on {
                    let sz = std::fs::metadata(&files[k]).map(|m| m.len()).unwrap_or(0);
                    eprintln!("m27aot-cc: {} bytes {sz} start {:.3} wall {:.3}", files[k].file_name().unwrap().to_string_lossy(), (st - tm.t0).as_secs_f64(), st.elapsed().as_secs_f64());
                }
            });
        }
    });
    tm.mark("compile");
    let errs = errs.into_inner().unwrap();
    if !errs.is_empty() {
        return Err(errs.join("\n"));
    }
    let obj = if portable {
        // no Apple ld: merge the objects in memory (link::Obj::merge)
        let mut all = vec![];
        for o in objs.iter().chain(extra_objs.iter()).chain(rt_prebuilt.iter()) {
            all.push(link::Obj::parse(std::fs::read(o).map_err(|e| format!("{}: {e}", o.display()))?)?);
        }
        link::Obj::merge(all)?
    } else {
        let merged = work.join("merged.o");
        run(Command::new("ld").args(["-r", "-arch", "x86_64", "-o"]).arg(&merged).args(&objs))?;
        link::Obj::parse(std::fs::read(&merged).map_err(|e| e.to_string())?)?
    };

    tm.mark("merge");
    let stamp = if stamp { Some(xlate_stamp(&backend, &m.data, &report_stamp())) } else { None };
    let out = link::link(link::LinkInput { m: &m, obj, patch, default_ord: -2, plan, nsites, stamp, redirect })?;
    tm.mark("link");
    // never a partial -o: the whole output is made and signed in --work, then renamed into place
    let out_name = Path::new(&output).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| name.clone());
    let tmp = work.join(format!("{out_name}.m27aot-out"));
    let tmp_s = tmp.to_string_lossy().into_owned();
    std::fs::write(&tmp, out).map_err(|e| format!("{tmp_s}: {e}"))?;
    set_executable(&tmp_s)?;
    tm.mark("write");
    if no_sign {
        finish_output(&tmp, &output)?;
        eprintln!("m27aot: wrote {output} (unsigned)");
        return Ok(());
    }
    if portable || rust_sign_flag {
        let like = codesign::read_identity(&m.data);
        rust_sign(&tmp_s, &out_name, ident_arg, ents.as_deref(), Some(&like), linker_signed, keep_reqs)?;
        tm.mark("sign");
        if qt_plugin(&m) {
            add_arm64_slice(&tmp_s, &m.data)?;
        }
        finish_output(&tmp, &output)?;
        eprintln!("m27aot: wrote {output}");
        return Ok(());
    }
    finish_output(&tmp, &output)?;
    // keep the input's signing identifier (launchd, TCC and WindowServer key on it)
    let ident = Command::new("codesign")
        .args(["-dv", &input])
        .output()
        .ok()
        .and_then(|o| {
            String::from_utf8_lossy(&o.stderr)
                .lines()
                .find_map(|l| l.strip_prefix("Identifier=").map(str::to_string))
        });
    let mut cs = Command::new("codesign");
    cs.args(["-s", "-", "-f"]);
    if let Some(id) = &ident {
        cs.args(["-i", id]);
    }
    if let Some(e) = &ents {
        let xml = std::fs::read(e).map_err(|x| format!("{e}: {x}"))?;
        match codesign::without_left_out(ident.as_deref().unwrap_or_default(), &xml)? {
            Some(less) => {
                let f = work.join("less.ents");
                std::fs::write(&f, less).map_err(|x| format!("{}: {x}", f.display()))?;
                cs.arg("--entitlements").arg(f);
            }
            None => {
                cs.args(["--entitlements", e]);
            }
        }
    }
    cs.arg(&output);
    run(&mut cs)?;
    if qt_plugin(&m) {
        add_arm64_slice(&output, &m.data)?;
    }
    eprintln!("m27aot: wrote {output}");
    Ok(())
}

/// The SDK's variadic selectors plus the private ones, sorted by byte order (the runtime's strcmp search).
fn objc_variadic_table() -> Vec<(&'static str, u8, u8, u8)> {
    let mut v: Vec<_> = variadic_db::OBJC_VARIADIC.iter().chain(bridge::OBJC_VARIADIC_PRIVATE).copied().collect();
    v.sort_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));
    v.dedup_by(|a, b| a.0 == b.0);
    v
}

#[cfg(test)]
mod qt_fat_tests {
    #[test]
    fn fat_file_of_the_two_slices() {
        let img = |ct: u32, st: u32, n: usize| {
            let mut v = vec![0u8; n];
            v[0..4].copy_from_slice(&0xfeedfacfu32.to_le_bytes());
            v[4..8].copy_from_slice(&ct.to_le_bytes());
            v[8..12].copy_from_slice(&st.to_le_bytes());
            v[n - 1] = 0x5a;
            v
        };
        let (x, a) = (img(0x0100_0007, 3, 20000), img(0x0100_000c, 0, 5000));
        let f = super::fat_with_arm64(&x, &a).unwrap();
        let be = |o: usize| u32::from_be_bytes(f[o..o + 4].try_into().unwrap());
        assert_eq!((be(0), be(4)), (0xcafebabe, 2));
        assert_eq!((be(8), be(12), be(16), be(20), be(24)), (0x0100_0007, 3, 0x4000, 20000, 14));
        assert_eq!((be(28), be(32), be(36), be(40), be(44)), (0x0100_000c, 0, 0xc000, 5000, 14));
        assert_eq!(&f[0x4000..0x4000 + 20000], &x[..]);
        assert_eq!(&f[0xc000..], &a[..]);
        // slices the wrong way round are refused
        assert!(super::fat_with_arm64(&a, &x).is_err());
    }
}

#[cfg(test)]
mod rt_inc_tests {
    use std::path::PathBuf;
    fn tmp(n: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("m27aot-inc-{n}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }
    #[test]
    fn inc_dir_prefers_rt_objs() {
        let (objs, baked) = (tmp("objs"), tmp("baked"));
        std::fs::write(objs.join("aot.h"), "").unwrap();
        std::fs::write(baked.join("aot.h"), "").unwrap();
        assert_eq!(super::resolve_inc_dir(Some(&objs), &baked).unwrap(), objs);
    }
    #[test]
    fn inc_dir_falls_back_then_errors() {
        let (objs, baked) = (tmp("objs2"), tmp("baked2"));
        let e = super::resolve_inc_dir(Some(&objs), &baked).unwrap_err();
        assert!(e.contains(&objs.display().to_string()) && e.contains(&baked.display().to_string()));
        std::fs::write(baked.join("aot.h"), "").unwrap();
        assert_eq!(super::resolve_inc_dir(Some(&objs), &baked).unwrap(), baked);
    }
    #[test]
    fn rt_headers_has_aot_h() {
        let rt = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("rt");
        assert!(super::rt_headers(&rt).contains(&"aot.h".to_string()));
    }
}

#[cfg(test)]
mod objc_variadic_tests {
    #[test]
    fn private_selectors_merged_sorted() {
        let v = super::objc_variadic_table();
        assert!(v.windows(2).all(|w| w[0].0.as_bytes() < w[1].0.as_bytes()));
        assert_eq!(v.iter().find(|e| e.0 == "format:"), Some(&("format:", 1, 1, 1)));
        assert_eq!(v.iter().find(|e| e.0 == "appendFormat:").map(|e| e.3), Some(2));
    }
}
