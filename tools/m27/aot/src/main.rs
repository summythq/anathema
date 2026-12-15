//! m27aot: ahead-of-time recompiler from arm64/arm64e Mach-O executables to native x86_64.
//!
//! usage: m27aot <input> -o <output> [--work DIR] [--entitlements FILE] [--jobs N] [--keep]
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
//!   --sign FILE          just (re)sign FILE in place [--ident ID] [--entitlements FILE]

mod bridge;
mod callsites;
mod csig_db;
mod swiftpk_db;
mod cfg;
mod codesign;
mod decode;
mod eh;
mod entries;
mod itanium;
mod lift;
mod link;
mod macho;
mod objc;
mod variadic_db;
mod x86names;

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
    for f in ["aot.h", "aot_rt.c", "aot_abi.c", "aot_eh.c", "aot_x86.s", "aot_cxx.cpp"] {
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

const RT_FILES: [&str; 5] = ["aot_rt.c", "aot_abi.c", "aot_eh.c", "aot_x86.s", "aot_cxx.cpp"];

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

/// Sign `path` with the built-in signer. `like` supplies identifier and entitlements to keep.
fn rust_sign(path: &str, ident: Option<String>, ents: Option<&str>, like: Option<&codesign::Identity>, linker_signed: bool) -> Result<(), String> {
    let buf = std::fs::read(path).map_err(|e| format!("{path}: {e}"))?;
    let ents_bytes = match ents {
        Some(f) => Some(std::fs::read(f).map_err(|e| format!("{f}: {e}"))?),
        None => None,
    };
    // the input's DER blob is reused when its XML blob is the very file given
    let der = match (like, &ents_bytes) {
        (Some(l), Some(e)) if l.ents_xml.as_deref().map(|x| &x[8..]) == Some(&e[..]) => l.ents_der.as_deref(),
        _ => None,
    };
    let ident = ident
        .or_else(|| like.and_then(|l| l.ident.clone()))
        .unwrap_or_else(|| Path::new(path).file_name().unwrap().to_string_lossy().into_owned());
    let out = codesign::sign(buf, &codesign::SignOpts { ident: &ident, ents: ents_bytes.as_deref(), ents_der: der, linker_signed })?;
    std::fs::write(path, out).map_err(|e| format!("{path}: {e}"))
}

/// `--dump-ents` / `--dump-ident` / `--arch` FILE: what 40-aot-portable.sh needs from `codesign -d` and `lipo -archs`.
/// `--dump-resolved` FILE lists the indirect calls and jumps the CFG pass resolved (address, import name or jump table).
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

fn main() {
    if let Err(e) = real_main() {
        eprintln!("m27aot: error: {e}");
        std::process::exit(1);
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
    let mut portable = cfg!(not(target_os = "macos")) || std::env::var_os("M27AOT_PORTABLE").is_some();
    let (mut no_sign, mut rust_sign_flag, mut linker_signed) = (false, false, false);
    let mut sdkfree = cfg!(not(target_os = "macos")) || std::env::var_os("M27AOT_SDKFREE").is_some();
    let mut dump: Option<(String, String)> = None;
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
            "--rt-objs" => {
                rt_objs = Some(args[i + 1].clone());
                i += 1
            }
            "--build-rt" => {
                build_rt_dir = Some(args[i + 1].clone());
                i += 1
            }
            "--dump-ents" | "--dump-ident" | "--arch" | "--dump-resolved" => {
                dump = Some((args[i].clone(), args[i + 1].clone()));
                i += 1
            }
            "--sign" => {
                sign_only = Some(args[i + 1].clone());
                i += 1
            }
            "--ident" => {
                ident_arg = Some(args[i + 1].clone());
                i += 1
            }
            "--opt" => {
                opt = args[i + 1].clone();
                i += 1
            }
            a => input = Some(a.to_string()),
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
        return rust_sign(&f, ident_arg, ents.as_deref(), None, linker_signed);
    }
    let input = input.ok_or("no input")?;
    let output = output.ok_or("no -o")?;
    let name = Path::new(&input).file_name().unwrap().to_string_lossy().into_owned();
    let work = PathBuf::from(work.unwrap_or_else(|| format!("work/{name}")));
    std::fs::create_dir_all(&work).map_err(|e| e.to_string())?;
    let rtdir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("rt");

    let data = std::fs::read(&input).map_err(|e| format!("{input}: {e}"))?;
    let m = macho::Macho::parse(data)?;
    eprintln!(
        "m27aot: {name}: {} segments, {} function starts, {} fixups, {} imports",
        m.segs.len(),
        m.func_starts.len(),
        m.fixups.len(),
        m.imports.len()
    );
    let p = cfg::Program::build(&m);
    eprintln!(
        "m27aot: {} instructions, {} starts, {} units, {} resolved indirect, {} tiny",
        p.insns.len(),
        p.starts.len(),
        p.units.len(),
        p.resolved.len(),
        p.tiny.len()
    );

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
    let mtypes = objc::method_types(&m);
    let typed = |s: &u64| mtypes.get(s).is_some_and(|enc| objc::needs_typed(enc));

    // Lift.
    let mut lf = lift::Lifter::new(&m, &p);
    lf.hints = callsites::scan(&p, &|i| bridge::reg_arg(&m.imports[i].name).is_some(), &|i| m.imports[i].name.starts_with("__Z"));
    let mut decls = String::from("#include \"aot.h\"\n");
    for t in refs.sites.values().collect::<std::collections::BTreeSet<_>>() {
        if plan.noroom.contains(t) {
            let k = if typed(t) { 'T' } else { 'E' };
            let _ = writeln!(decls, "extern __attribute__((visibility(\"hidden\"))) char S_{t:x}[] __asm__(\"_{k}_{t:x}\");");
        }
    }
    lf.noroom = plan.noroom.clone();
    lf.refs = refs;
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
    for u in &p.units {
        lf.lift_unit(u, &mut chunk);
        nin += u.addrs.len();
        if nin > per_file * 40 {
            flush(&mut chunk, &mut fidx, &mut files)?;
            nin = 0;
        }
    }
    flush(&mut chunk, &mut fidx, &mut files)?;
    if !lf.dead_unsup.is_empty() {
        eprintln!("m27aot: unreachable words that do not decode (data in __text): {:?}", lf.dead_unsup);
    }
    if !lf.unsup.is_empty() {
        eprintln!("m27aot: unsupported instruction kinds (lifted as traps): {:?}", lf.unsup);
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
    let (mut bs, mut bc) = bridge::emit(&imps);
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
    let _ = writeln!(ft, "__attribute__((visibility(\"hidden\"))) const aot_fent aot_ftab[] = {{");
    let mut nplain = 0;
    for &(s, u, e) in &starts {
        let first = p.units[u].entries[0];
        let _ = writeln!(ft, "  {{ 0x{:x}, U_{first:x}, {e} }},", s - m.base);
        // bit 32 of the entry word: the function is not async, so aot_enter returns with a plain `ret` whatever
        // follows the caller's call (see Program::returns_plainly)
        let plain = p.returns_plainly(&m.imports, s);
        nplain += plain as usize;
        let ew = e as u64 | (plain as u64) << 32;
        let _ = writeln!(
            ents_s,
            "\t.globl _E_{s:x}\n\t.p2align 3\n_E_{s:x}:\n\tlea r11, [rip + _U_{first:x}]\n\tmov r10, {ew}\n\tjmp _aot_enter"
        );
    }
    eprintln!("m27aot: {} entries, {nplain} return plainly (never `ret 8`)", starts.len());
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
    eprintln!("m27aot: {} objc methods, {ntyped} entered by signature", mtypes.len());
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
    if !portable {
        files.push(rtdir.join("aot_rt.c"));
        files.push(rtdir.join("aot_abi.c"));
        files.push(rtdir.join("aot_eh.c"));
        files.push(rtdir.join("aot_x86.s"));
    }
    // arm64 libc++ strings use the alternate layout; give binaries that call libc++'s string
    // members definitions with that layout (rt/aot_cxx.cpp)
    let need_cxx = m.imports.iter().any(|i| {
        let n = &i.name;
        n.starts_with("__ZNSt3__1") || n.starts_with("__ZNKSt3__1") || n.starts_with("__ZTVNSt3__1") || n.starts_with("__ZTTNSt3__1")
    } && ["basic_string", "stringbuf", "stringstream", "to_string", "getline", "_category", "filesystem", "6locale4name"].iter().any(|k| i.name.contains(k)));
    if need_cxx && !portable {
        files.push(rtdir.join("aot_cxx.cpp"));
    }
    let mut inc_dir = rtdir.clone();
    let portable_cc = if portable { Some(find_cc()?) } else { None };
    let mut rt_prebuilt: Vec<PathBuf> = vec![];
    if portable {
        let dir = PathBuf::from(rt_objs.or_else(|| std::env::var("M27AOT_RT_OBJS").ok()).unwrap_or_else(|| rtdir.join("prebuilt").to_string_lossy().into_owned()));
        inc_dir = resolve_inc_dir(Some(&dir), &rtdir)?;
        for f in RT_FILES {
            if f == "aot_cxx.cpp" && !need_cxx {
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
    let obj = if portable {
        // no Apple ld: merge the objects in memory (link::Obj::merge)
        let mut all = vec![];
        for o in objs.iter().chain(rt_prebuilt.iter()) {
            all.push(link::Obj::parse(std::fs::read(o).map_err(|e| format!("{}: {e}", o.display()))?)?);
        }
        link::Obj::merge(all)?
    } else {
        let merged = work.join("merged.o");
        run(Command::new("ld").args(["-r", "-arch", "x86_64", "-o"]).arg(&merged).args(&objs))?;
        link::Obj::parse(std::fs::read(&merged).map_err(|e| e.to_string())?)?
    };

    let out = link::link(link::LinkInput { m: &m, obj, patch, default_ord: -2, plan, nsites })?;
    std::fs::write(&output, out).map_err(|e| e.to_string())?;
    set_executable(&output)?;
    if no_sign {
        eprintln!("m27aot: wrote {output} (unsigned)");
        return Ok(());
    }
    if portable || rust_sign_flag {
        let like = codesign::read_identity(&m.data);
        rust_sign(&output, None, ents.as_deref(), Some(&like), linker_signed)?;
        eprintln!("m27aot: wrote {output}");
        return Ok(());
    }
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
        cs.args(["--entitlements", e]);
    }
    cs.arg(&output);
    run(&mut cs)?;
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
