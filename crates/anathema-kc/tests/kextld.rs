//! anathema-kextld against objects clang builds the way the kexts' build.sh does (`-mkernel -fapple-kext`).
//! The linked kext is loaded and relocated the way kcbuild.py / link.rs do it, then checked. Skipped when no
//! clang that targets x86_64-apple-macos is installed.

mod support;

use anathema_kc::kextld::link_objects;
use anathema_kc::{link, Config};
use anathema_kc::macho::Macho;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;

const LOAD: u64 = 0xffff_ff80_0300_0000;

fn clang(dir: &Path, name: &str, src: &str, cxx: bool, extra: &[&str]) -> Option<Vec<u8>> {
    let ext = if cxx { "cpp" } else { "c" };
    let s = dir.join(format!("{name}.{ext}"));
    let o = dir.join(format!("{name}.o"));
    std::fs::write(&s, src).unwrap();
    let mut c = Command::new(if cxx { "clang++" } else { "clang" });
    // as tools/m27/kext/portable/clang compiles: static destructors in __mod_term_func, not __cxa_atexit
    c.args(["-target", "x86_64-apple-macos12.0", "-mkernel", "-fno-builtin", "-O2", "-c"]);
    c.args(["-mllvm", "-disable-atexit-based-global-dtor-lowering"]);
    if cxx {
        c.args(["-fapple-kext", "-std=gnu++17", "-fno-rtti", "-fno-exceptions"]);
    }
    c.args(extra).arg(&s).arg("-o").arg(&o);
    match c.output() {
        Ok(out) if out.status.success() => Some(std::fs::read(&o).unwrap()),
        Ok(out) => panic!("clang failed on {name}: {}", String::from_utf8_lossy(&out.stderr)),
        Err(_) => None,
    }
}

fn tmpdir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("kextld-test-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

const MAIN_C: &str = r#"
typedef struct { int id; char name[64]; char rest[160]; } kmod_info_t;  /* kcbuild writes up to +188 */
__attribute__((visibility("default"))) kmod_info_t kmod_info = { 7, "net.summyt.test" };
extern int IOLog(const char *, ...);
extern int kernel_counter;                                       /* GOT_LOAD */
extern __attribute__((visibility("hidden"))) int hidden_import;  /* lea of an import -> GOT load */
static const char *names[] = { "zero", "one", "two" };           /* rebased pointers into __cstring */
int (*logger)(const char *, ...) = IOLog;                        /* external pointer */
int shared_weak(void);
int tentative;                                                   /* a common with -fcommon */
const char *name_of(int i) { return names[i]; }
int count(void) { return kernel_counter + shared_weak(); }
int *hidden_addr(void) { return &hidden_import; }
int say(int i) { return IOLog("%s\n", name_of(i)); }
int branchy(int i) {                                              /* a jump table: SUBTRACTOR pairs */
    switch (i) {
    case 0: return IOLog("a"); case 1: return IOLog("b") + 1; case 2: return IOLog("c") + 2;
    case 3: return IOLog("d") + 3; case 4: return IOLog("e") + 4; case 5: return IOLog("f") + 5;
    default: return -1;
    }
}
"#;

const WEAK_C: &str = r#"
__attribute__((weak)) int shared_weak(void) { return 1; }
"#;
const STRONG_C: &str = r#"
int shared_weak(void) { return 2; }
"#;

const CLASS_CPP: &str = r#"
extern "C" int IOLog(const char *, ...);
struct Base { virtual int f(); virtual ~Base(); };
struct Mine : Base { int v = IOLog("init"); int f() override; };  /* v needs a constructor call */
int Mine::f() { return IOLog("mine"); }
static Mine instance;                                  /* static constructor in __mod_init_func */
extern "C" Base *the_instance() { return &instance; }
"#;

struct Loaded {
    m: Macho,
    img: Vec<u8>,
    imports: HashMap<String, u64>,
}

/// copy the segments and apply the relocations exactly as kcbuild.py does; imports get fake addresses
fn load(kext: Vec<u8>) -> Loaded {
    let m = Macho::parse(kext.clone()).unwrap();
    assert_eq!(u32::from_le_bytes(kext[12..16].try_into().unwrap()), 0xb, "MH_KEXT_BUNDLE");
    let size = m.segs.iter().filter(|s| s.name != "__LINKEDIT").map(|s| s.vm + s.vs).max().unwrap();
    let mut img = vec![0u8; size as usize];
    for s in m.segs.iter().filter(|s| s.name != "__LINKEDIT") {
        img[s.vm as usize..(s.vm + s.fs) as usize].copy_from_slice(&kext[s.fo as usize..(s.fo + s.fs) as usize]);
    }
    let dy = m.dysymtab.unwrap();
    let st = m.symtab.unwrap();
    let sym = |i: usize| -> String {
        let o = st[0] as usize + 16 * i;
        let strx = u32::from_le_bytes(kext[o..o + 4].try_into().unwrap()) as usize;
        let s = &kext[st[2] as usize + strx..];
        String::from_utf8_lossy(&s[..s.iter().position(|&c| c == 0).unwrap()]).into_owned()
    };
    let mut imports = HashMap::new();
    for k in 0..dy[15] as usize {
        let o = dy[14] as usize + 8 * k;
        let ra = i32::from_le_bytes(kext[o..o + 4].try_into().unwrap()) as usize;
        let w = u32::from_le_bytes(kext[o + 4..o + 8].try_into().unwrap());
        let (sn, ty, ln, pc) = ((w & 0xff_ffff) as usize, w >> 28, (w >> 25) & 3, (w >> 24) & 1);
        let name = sym(sn);
        let n = imports.len() as u64;
        let s = *imports.entry(name).or_insert(0xffff_ff80_0010_0000 + 0x100 * n);
        match (ty, ln, pc) {
            (0, 3, 0) => {
                let add = u64::from_le_bytes(img[ra..ra + 8].try_into().unwrap());
                img[ra..ra + 8].copy_from_slice(&(s.wrapping_add(add)).to_le_bytes());
            }
            (2, 2, 1) => {
                assert!(img[ra - 1] == 0xe8 || img[ra - 1] == 0xe9, "BRANCH relocation not on a call or jmp at {ra:#x}");
                let add = i32::from_le_bytes(img[ra..ra + 4].try_into().unwrap()) as i64;
                let v = s as i64 + add - (LOAD as i64 + ra as i64 + 4);
                img[ra..ra + 4].copy_from_slice(&(v as i32).to_le_bytes());
            }
            other => panic!("external relocation kcbuild does not apply: {other:?}"),
        }
    }
    for k in 0..dy[17] as usize {
        let o = dy[16] as usize + 8 * k;
        let ra = i32::from_le_bytes(kext[o..o + 4].try_into().unwrap()) as usize;
        let w = u32::from_le_bytes(kext[o + 4..o + 8].try_into().unwrap());
        assert_eq!((w >> 28, (w >> 25) & 3, (w >> 24) & 1), (0, 3, 0), "local relocation kcbuild does not apply");
        let v = u64::from_le_bytes(img[ra..ra + 8].try_into().unwrap());
        img[ra..ra + 8].copy_from_slice(&(v + LOAD).to_le_bytes());
    }
    Loaded { m, img, imports }
}

impl Loaded {
    fn export(&self, name: &str) -> u64 {
        // the dysymtab's extdef range: what kcbuild.py and link.rs export to other kexts
        self.m.exports().unwrap().into_iter().find(|e| e.0 == name).unwrap_or_else(|| panic!("no export {name}")).1
    }
    fn q(&self, at: u64) -> u64 {
        u64::from_le_bytes(self.img[at as usize..at as usize + 8].try_into().unwrap())
    }
    fn cstr(&self, va: u64) -> String {
        let at = (va - LOAD) as usize;
        let s = &self.img[at..];
        String::from_utf8_lossy(&s[..s.iter().position(|&c| c == 0).unwrap()]).into_owned()
    }
    /// target of a rip-relative operand whose disp32 ends at `end` (offset in the image)
    fn rip(&self, disp_at: usize) -> u64 {
        let d = i32::from_le_bytes(self.img[disp_at..disp_at + 4].try_into().unwrap()) as i64;
        (disp_at as i64 + 4 + d) as u64
    }
    fn sect(&self, seg: &str, name: &str) -> (u64, u64) {
        let s = self.m.sects.iter().find(|s| s.seg == seg && s.name == name).unwrap_or_else(|| panic!("no {seg},{name}"));
        (s.addr, s.size)
    }
}

fn build(tag: &str, with_strong: bool) -> Option<(Loaded, anathema_kc::kextld::Report)> {
    let d = tmpdir(tag);
    let main = clang(&d, "main", MAIN_C, false, &["-fcommon"])?;
    let weak = clang(&d, "weak", WEAK_C, false, &[])?;
    let class = clang(&d, "class", CLASS_CPP, true, &[])?;
    let mut objs = vec![("main.o".to_string(), main), ("weak.o".to_string(), weak), ("class.o".to_string(), class)];
    if with_strong {
        objs.push(("strong.o".to_string(), clang(&d, "strong", STRONG_C, false, &[])?));
    }
    let (kext, report) = link_objects(objs).unwrap();
    let _ = std::fs::remove_dir_all(&d);
    Some((load(kext), report))
}

#[test]
fn links_a_kext_kcbuild_can_relocate() {
    let Some((l, r)) = build("main", false) else {
        return eprintln!("skip: no clang for x86_64-apple-macos");
    };
    // layout as Apple's kexts: __TEXT holds the header at 0, then __DATA, then __LINKEDIT
    assert_eq!(l.m.segs[0].name, "__TEXT");
    assert_eq!(l.m.segs[0].vm, 0);
    assert!(l.m.segs.iter().any(|s| s.name == "__DATA"));
    assert_eq!(l.m.segs.last().unwrap().name, "__LINKEDIT");
    assert!(!l.m.sects.iter().any(|s| s.name == "__compact_unwind" || s.name == "__eh_frame"));

    // kmod_info is exported where kcbuild looks for it, with its contents
    let km = l.export("_kmod_info");
    assert_eq!(l.q(km) as u32, 7);
    assert_eq!(l.cstr(LOAD + km + 4), "net.summyt.test");

    // rebased pointer table into __cstring (clang puts `static const char *names[]` in __DATA,__const)
    let (data, dsize) = l.sect("__DATA", "__const");
    let (cs, cssize) = l.sect("__TEXT", "__cstring");
    let strs: Vec<String> = (0..dsize / 8)
        .map(|k| l.q(data + 8 * k))
        .filter(|&v| v >= LOAD + cs && v < LOAD + cs + cssize)
        .map(|v| l.cstr(v))
        .collect();
    for w in ["zero", "one", "two"] {
        assert!(strs.iter().any(|s| s == w), "no rebased pointer to {w:?} in __DATA,__const: {strs:?}");
    }

    // the external pointer `logger` = IOLog
    let logger = l.export("_logger");
    assert_eq!(l.q(logger), l.imports["_IOLog"]);

    // GOT: kernel_counter and hidden_import (lea rewritten to mov) both load through slots naming them
    let (got, gsize) = l.sect("__DATA", "__got");
    let slots: Vec<u64> = (0..gsize / 8).map(|k| l.q(got + 8 * k)).collect();
    assert!(slots.contains(&l.imports["_kernel_counter"]));
    assert!(slots.contains(&l.imports["_hidden_import"]));
    assert_eq!(r.lea_to_got, 1, "hidden_import is reached with lea and must become a GOT load");
    let f = l.export("_hidden_addr") as usize;
    let at = (f..f + 16).find(|&i| l.img[i] == 0x8b && l.img[i - 1] & 0xf8 == 0x48 && l.img[i + 1] & 0xc7 == 0x05).expect("movq x(%rip)");
    assert_eq!(l.q(l.rip(at + 2)), l.imports["_hidden_import"]);

    // the weak definition in weak.o is the one used
    assert!(r.exports.iter().any(|e| e.0 == "_shared_weak"));
    assert!(!r.imports.contains(&"_shared_weak".to_string()));

    // the tentative definition got space in __common
    let (cm, csz) = l.sect("__DATA", "__common");
    let t = l.export("_tentative");
    assert!(t >= cm && t + 4 <= cm + csz);

    // C++: the vtable names Mine::f (rebased) and the base destructor (import); the constructor is registered
    let vt = l.export("__ZTV4Mine");
    let mf = l.export("__ZN4Mine1fEv");
    assert_eq!(l.q(vt + 16), LOAD + mf);
    let (tx, txsize) = l.sect("__TEXT", "__text");
    for list in ["__mod_init_func", "__mod_term_func"] {
        let (at, size) = l.sect("__DATA", list);
        assert_eq!(size, 8, "{list}: one entry");
        let f = l.q(at);
        assert!(f >= LOAD + tx && f < LOAD + tx + txsize, "{list} entry {f:#x} is not in __text");
    }
    assert!(!r.imports.iter().any(|n| n == "___cxa_atexit"));
}

#[test]
fn jump_table_entries_point_into_the_function() {
    let Some((l, _)) = build("jt", false) else {
        return eprintln!("skip: no clang for x86_64-apple-macos");
    };
    // x86_64 Darwin keeps jump tables in __text (data in code), as `.long LBBx - LJTI` the assembler resolves:
    // `lea table(%rip), %rcx` then six entries relative to the table, each landing inside _branchy
    let f = l.export("_branchy") as usize;
    let lea = (f..f + 0x40).find(|&i| l.img[i..i + 3] == [0x48, 0x8d, 0x0d]).expect("lea table(%rip), %rcx in _branchy");
    let table = l.rip(lea + 3) as i64;
    for k in 0..6 {
        let at = table as usize + 4 * k;
        let dest = table + i32::from_le_bytes(l.img[at..at + 4].try_into().unwrap()) as i64;
        assert!(dest > f as i64 && dest < table, "jump table entry {k} goes to {dest:#x}, outside _branchy ({f:#x}..{table:#x})");
    }
}

#[test]
fn symbol_differences_survive_moving_sections() {
    // a difference of two global symbols in different sections: the assembler leaves a SUBTRACTOR + UNSIGNED pair
    let d = tmpdir("sub");
    let src = r#"
int first(void) { return 1; }
int value = 5;
__asm__(".section __DATA,__const\n.globl _diff\n.p2align 3\n_diff: .quad _value - _first + 16\n");
"#;
    let Some(o) = clang(&d, "sub", src, false, &[]) else {
        return eprintln!("skip: no clang for x86_64-apple-macos");
    };
    let pad = clang(&d, "pad", "int padding(void) { return 2; }\nchar big[0x3000] = {1};\n", false, &[]).unwrap();
    // pad.o first, so sub.o's sections land at different offsets than in the object
    let (kext, _) = link_objects(vec![("pad.o".into(), pad), ("sub.o".into(), o)]).unwrap();
    let l = load(kext);
    let (v, fst, diff) = (l.export("_value"), l.export("_first"), l.export("_diff"));
    assert_eq!(l.q(diff) as i64, v as i64 - fst as i64 + 16);
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn strong_definition_beats_weak() {
    let Some((l, _)) = build("strong", true) else {
        return eprintln!("skip: no clang for x86_64-apple-macos");
    };
    // shared_weak() from strong.o returns 2: `mov $2, %eax` (b8 02 00 00 00), after the frame setup -mkernel keeps
    let f = l.export("_shared_weak") as usize;
    let body = &l.img[f..f + 16];
    assert!(body.windows(5).any(|w| w == [0xb8, 0x02, 0, 0, 0]), "weak.o's definition was linked: {body:02x?}");
}

#[test]
fn duplicate_strong_symbols_are_refused() {
    let d = tmpdir("dup");
    let (Some(a), Some(b)) = (clang(&d, "a", STRONG_C, false, &[]), clang(&d, "b", STRONG_C, false, &[])) else {
        return eprintln!("skip: no clang for x86_64-apple-macos");
    };
    let e = link_objects(vec![("a.o".into(), a), ("b.o".into(), b)]).err().expect("must fail").to_string();
    assert!(e.contains("duplicate symbol _shared_weak"), "{e}");
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn refuses_non_objects() {
    let e = link_objects(vec![("x".into(), vec![0u8; 64])]).err().unwrap().to_string();
    assert!(e.contains("not an x86_64 Mach-O"), "{e}");
}

/// the kextld output through the collection linker kcbuild.py's port uses for xkc.bin, with a kernel that exports
/// every import: nothing unresolved, and an external pointer and a GOT slot hold the kernel's addresses
#[test]
fn collection_linker_takes_the_kext() {
    let d = tmpdir("kc");
    let (Some(main), Some(weak), Some(class)) = (
        clang(&d, "main", MAIN_C, false, &["-fcommon"]),
        clang(&d, "weak", WEAK_C, false, &[]),
        clang(&d, "class", CLASS_CPP, true, &[]),
    ) else {
        return eprintln!("skip: no clang for x86_64-apple-macos");
    };
    let (kext, r) = link_objects(vec![("main.o".into(), main), ("weak.o".into(), weak), ("class.o".into(), class)]).unwrap();
    let kaddr = |i: usize| 0xffff_ff80_0010_0000u64 + 0x40 * i as u64;
    let exports: Vec<(&'static str, u64)> = r.imports.iter().enumerate().map(|(i, n)| (&*Box::leak(n.clone().into_boxed_str()), kaddr(i))).collect();
    let kernel = support::build_kext(&support::KextSpec { exports, ..Default::default() });
    std::fs::write(d.join("kernel"), kernel).unwrap();
    let b = d.join("ext/Test.kext/Contents");
    std::fs::create_dir_all(b.join("MacOS")).unwrap();
    std::fs::write(b.join("MacOS/Test"), &kext).unwrap();
    std::fs::write(
        b.join("Info.plist"),
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<plist version=\"1.0\"><dict><key>CFBundleIdentifier</key><string>net.summyt.test</string><key>CFBundleExecutable</key><string>Test</string><key>OSBundleLibraries</key><dict></dict></dict></plist>\n",
    )
    .unwrap();
    const BASE: u64 = 0xffff_ff80_0200_0000;
    let cfg = Config { kernel: d.join("kernel"), ext: vec![d.join("ext")], base: BASE, roots: vec!["net.summyt.test".into()], ..Default::default() };
    let out = link(&cfg).unwrap();
    let report = out.report.to_string();
    assert!(!report.contains("UNRESOLVED"), "{report}");
    let line = out.map.lines().find(|l| l.starts_with("net.summyt.test ")).expect("kext in the map");
    let load = u64::from_str_radix(line.split(' ').nth(1).unwrap().trim_start_matches("0x"), 16).unwrap();
    let rd = |off: u64| u64::from_le_bytes(out.xkc[(64 + load - BASE + off) as usize..][..8].try_into().unwrap());
    let ex = anathema_kc::macho::Macho::parse(kext.clone()).unwrap().exports().unwrap();
    let sym = |n: &str| ex.iter().find(|e| e.0 == n).unwrap().1;
    let iolog = kaddr(r.imports.iter().position(|n| n == "_IOLog").unwrap());
    assert_eq!(rd(sym("_logger")), iolog, "external pointer to the kernel's IOLog");
    let m = anathema_kc::macho::Macho::parse(kext).unwrap();
    let got = m.sects.iter().find(|s| s.name == "__got").unwrap();
    let counter = kaddr(r.imports.iter().position(|n| n == "_kernel_counter").unwrap());
    assert!((0..got.size / 8).any(|k| rd(got.addr + 8 * k) == counter), "GOT slot for kernel_counter");
    let vt = sym("__ZTV4Mine");
    assert_eq!(rd(vt + 16), load + sym("__ZN4Mine1fEv"), "vtable entry rebased to the load address");
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn static_destructors_go_in_mod_term_func_and_atexit_is_refused() {
    let d = tmpdir("dtor");
    let src = "struct S { ~S(); }; static S s;\nextern \"C\" void *keep() { return &s; }\n";
    let Some(good) = clang(&d, "good", src, true, &[]) else {
        return eprintln!("skip: no clang for x86_64-apple-macos");
    };
    let (kext, r) = link_objects(vec![("good.o".into(), good)]).unwrap();
    assert!(!r.imports.iter().any(|n| n == "___cxa_atexit"));
    let m = Macho::parse(kext).unwrap();
    assert!(m.sects.iter().any(|s| s.name == "__mod_term_func" && s.size == 8), "one destructor in __mod_term_func");
    // without the flag (plain clang++, as before the fix) upstream LLVM calls __cxa_atexit: kextld refuses it
    let s = d.join("bad.cpp");
    std::fs::write(&s, src).unwrap();
    let st = Command::new("clang++")
        .args(["-target", "x86_64-apple-macos12.0", "-mkernel", "-fapple-kext", "-fno-rtti", "-fno-exceptions", "-O2", "-c"])
        .arg(&s)
        .arg("-o")
        .arg(d.join("bad.o"))
        .status()
        .unwrap();
    assert!(st.success());
    let bad = std::fs::read(d.join("bad.o")).unwrap();
    if bad.windows(13).any(|w| w == b"___cxa_atexit") {
        let e = link_objects(vec![("bad.o".into(), bad)]).err().expect("must refuse __cxa_atexit").to_string();
        assert!(e.contains("disable-atexit-based-global-dtor-lowering"), "{e}");
    }
    let _ = std::fs::remove_dir_all(&d);
}

impl Loaded {
    /// where the first `lea x(%rip), %reg` in the function at `func` points (image offset)
    fn lea_target(&self, func: u64) -> u64 {
        let f = func as usize;
        let i = (f..f + 32)
            .find(|&i| self.img[i] & 0xfb == 0x48 && self.img[i + 1] == 0x8d && self.img[i + 2] & 0xc7 == 0x05)
            .unwrap_or_else(|| panic!("no rip-relative lea in the function at {func:#x}"));
        self.rip(i + 3)
    }
}

const LOCALS_C: &str = r#"
extern int IOLog(const char *, ...);
static __attribute__((noinline)) int helper(int x) { return IOLog("helper %d", x) + x; }
__attribute__((visibility("hidden"))) int hidden_fn(int x) { return helper(x) * 2; }
int visible(int x) { return hidden_fn(x); }
"#;

#[test]
fn local_symbols_are_kept_for_panic_backtraces() {
    let d = tmpdir("locals");
    let Some(o) = clang(&d, "locals", LOCALS_C, false, &[]) else { return };
    let (kext, r) = link_objects(vec![("locals.o".into(), o)]).unwrap();
    let _ = std::fs::remove_dir_all(&d);
    let l = load(kext);
    let dy = l.m.dysymtab.unwrap();
    assert_eq!(dy[0], 0, "locals start the symbol table");
    assert_eq!(dy[1] as usize, r.locals);
    let locals: HashMap<String, (u8, u64)> =
        (0..dy[1]).map(|i| l.m.sym_at(i).unwrap()).map(|s| (s.name, (s.n_type, s.value))).collect();
    let text = l.sect("__TEXT", "__text");
    // a static function: a plain local; a hidden one: local, marked "was a private extern" as ld64 does
    let (t, helper) = locals["_helper"];
    assert_eq!(t, 0x0e, "static helper is N_SECT");
    assert!(helper >= text.0 && helper < text.0 + text.1, "helper's address is in __text");
    assert_eq!(locals["_hidden_fn"].0, 0x1e, "hidden_fn is N_SECT|N_PEXT");
    assert!(!locals.keys().any(|n| n.starts_with(['l', 'L'])), "assembler temporaries are not kept");
    // exports and imports are unchanged, and external relocations still name the right import
    assert!(l.m.exports().unwrap().iter().all(|e| e.0 != "_hidden_fn" && e.0 != "_helper"));
    l.export("_visible");
    assert!(l.imports.contains_key("_IOLog"), "BRANCH relocation's symbol index skips the locals");
    // what kcbuild.py and link.rs look up still finds the definition
    assert_eq!(l.m.find_sym("_visible").unwrap(), Some(l.export("_visible")));
}

const DATA_A_C: &str = r#"
int kext_counter = 5;
"#;
const DATA_B_C: &str = r#"
extern int kext_counter;      /* defined in the kext: the GOT load becomes a lea */
extern int kernel_thing;      /* an import: keeps its GOT slot */
int *counter_addr(void) { return &kext_counter; }
int *kernel_addr(void) { return &kernel_thing; }
"#;

#[test]
fn got_loads_of_kext_symbols_become_lea() {
    let d = tmpdir("relax");
    let Some(a) = clang(&d, "a", DATA_A_C, false, &[]) else { return };
    let b = clang(&d, "b", DATA_B_C, false, &[]).unwrap();
    let (kext, r) = link_objects(vec![("a.o".into(), a), ("b.o".into(), b)]).unwrap();
    let _ = std::fs::remove_dir_all(&d);
    assert!(r.got_relaxed >= 1, "clang loads kext_counter through the GOT; it must be relaxed");
    assert_eq!(r.got_slots, 1, "only the import keeps a slot");
    let l = load(kext);
    assert_eq!(l.lea_target(l.export("_counter_addr")), l.export("_kext_counter"));
    // the import still goes through its slot, filled with the kernel's address by the external relocation
    let f = l.export("_kernel_addr") as usize;
    let i = (f..f + 32).find(|&i| l.img[i] & 0xfb == 0x48 && l.img[i + 1] == 0x8b && l.img[i + 2] & 0xc7 == 0x05).unwrap();
    let slot = l.rip(i + 3);
    assert_eq!(l.q(slot), l.imports["_kernel_thing"]);
}

const STR_A_C: &str = r#"
const char *pa = "same text\n";
const char *only_a = "only in a\n";
const char *fa(void) { return "same text\n"; }
"#;
const STR_B_C: &str = r#"
const char *pb = "same text\n";
const char *pc = "xsame text\n" + 1;   /* points into the middle of a string */
"#;

#[test]
fn identical_strings_are_merged_across_objects() {
    let d = tmpdir("strings");
    let Some(a) = clang(&d, "a", STR_A_C, false, &[]) else { return };
    let b = clang(&d, "b", STR_B_C, false, &[]).unwrap();
    let (kext, r) = link_objects(vec![("a.o".into(), a), ("b.o".into(), b)]).unwrap();
    let _ = std::fs::remove_dir_all(&d);
    assert_eq!(r.strings_merged, 1);
    let l = load(kext);
    let (addr, size) = l.sect("__TEXT", "__cstring");
    let body = &l.img[addr as usize..(addr + size) as usize];
    let strings: Vec<&[u8]> = body.split(|&c| c == 0).filter(|s| !s.is_empty()).collect();
    assert_eq!(strings.iter().filter(|s| **s == b"same text\n").count(), 1, "one copy of the shared string");
    // every reference lands on the right text: pointers (local relocations) and code (rip-relative lea)
    let (pa, pb, pc) = (l.q(l.export("_pa")), l.q(l.export("_pb")), l.q(l.export("_pc")));
    assert_eq!(pa, pb, "both objects' pointers share the merged copy");
    assert_eq!(l.cstr(pa), "same text\n");
    assert_eq!(l.cstr(l.q(l.export("_only_a"))), "only in a\n");
    assert_eq!(l.cstr(pc), "same text\n");
    assert_eq!(l.cstr(pc - 1), "xsame text\n", "an offset into a string keeps its offset");
    assert_eq!(l.lea_target(l.export("_fa")) + LOAD, pa);
}
