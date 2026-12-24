//! The KPI import check: synthetic kexts and symbol set files only.
mod support;

use anathema_kc::{link, Config};
use std::fs;
use std::path::{Path, PathBuf};
use support::*;

/// `<root>/<name>.kext` with an Info.plist and, when given, Contents/MacOS/<name>.
fn bundle(root: &Path, name: &str, id: &str, exe: &[u8], libs: &[&str], extra: &str) {
    let dir = root.join(format!("{name}.kext"));
    fs::create_dir_all(dir.join("Contents/MacOS")).unwrap();
    let libs: String = libs.iter().map(|l| format!("<key>{l}</key><string>1.0</string>")).collect();
    let info = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<plist version=\"1.0\"><dict><key>CFBundleIdentifier</key><string>{id}</string><key>CFBundleExecutable</key><string>{name}</string><key>OSBundleLibraries</key><dict>{libs}</dict>{extra}</dict></plist>\n"
    );
    fs::write(dir.join("Contents/Info.plist"), info).unwrap();
    fs::write(dir.join("Contents/MacOS").join(name), exe).unwrap();
}

/// A kernel defining `_public_fn` (in the test KPI set) and `_private_fn` (in none).
fn setup(tag: &str) -> (PathBuf, PathBuf) {
    let dir = temp_dir(tag);
    let ext = dir.join("ext");
    let k = build_kext(&KextSpec { exports: vec![("_public_fn", 0xffff_ff80_0010_0000), ("_private_fn", 0xffff_ff80_0010_0100)], ..Default::default() });
    fs::write(dir.join("kernel"), k).unwrap();
    // a symbol set file is all undefined externals, like System.kext/PlugIns/*
    let set = build_kext(&KextSpec { imports: vec!["_public_fn"], ..Default::default() });
    bundle(&ext, "Set", "com.apple.kpi.test", &set, &[], "<key>OSKernelResource</key><true/>");
    let a = KextSpec { exports: vec![("_foo", 0x1010)], data: vec![0; 0x200], kmod_info_at: Some(0x4000), ..Default::default() };
    bundle(&ext, "A", "com.test.a", &build_kext(&a), &["com.apple.kpi.test"], "");
    (dir, ext)
}

fn importer(ext: &Path, name: &str, id: &str, imports: Vec<&'static str>, libs: &[&str]) {
    let mut s = KextSpec { imports: imports.clone(), data: vec![0; 0x200], kmod_info_at: Some(0x4000), ..Default::default() };
    s.ext_relocs = imports.iter().enumerate().map(|(i, n)| (0x4008 + 8 * i as i32, s.import_index(n), 0, 3, false)).collect();
    bundle(ext, name, id, &build_kext(&s), libs, "");
}

fn cfg(dir: &Path, ext: &Path, root: &str) -> Config {
    Config { kernel: dir.join("kernel"), ext: vec![ext.to_path_buf()], base: 0xffff_ff80_0200_0000, roots: vec![root.into()], ..Default::default() }
}

fn non_kpi(c: &Config) -> Vec<String> {
    let r = link(c).unwrap().report;
    let Some(at) = r.lines.iter().position(|l| l.starts_with("non-KPI imports")) else { return Vec::new() };
    r.lines[at + 1..].iter().take_while(|l| l.starts_with("   ") && l.contains(": ")).cloned().collect()
}

#[test]
fn symbol_in_a_declared_set_passes() {
    let (dir, ext) = setup("kpi-in");
    importer(&ext, "B", "com.test.b", vec!["_public_fn"], &["com.apple.kpi.test"]);
    assert_eq!(non_kpi(&cfg(&dir, &ext, "com.test.b")), Vec::<String>::new());
}

#[test]
fn kernel_symbol_outside_every_set_is_listed_and_fails_with_kpi_error() {
    let (dir, ext) = setup("kpi-out");
    importer(&ext, "B", "com.test.b", vec!["_public_fn", "_private_fn"], &["com.apple.kpi.test"]);
    let mut c = cfg(&dir, &ext, "com.test.b");
    assert_eq!(non_kpi(&c), ["   com.test.b _private_fn: kernel only, in no KPI set"]);
    // the link itself is unchanged: the symbol still resolves to the kernel's address
    let out = link(&c).unwrap();
    let lb = out.map.lines().find(|l| l.starts_with("com.test.b ")).unwrap().split(' ').nth(1).unwrap().to_string();
    let lb = u64::from_str_radix(lb.trim_start_matches("0x"), 16).unwrap();
    let at = (64 + lb - c.base + 0x4010) as usize;
    assert_eq!(u64::from_le_bytes(out.xkc[at..at + 8].try_into().unwrap()), 0xffff_ff80_0010_0100);
    c.kpi_error = true;
    let err = format!("{:#}", link(&c).unwrap_err());
    assert!(err.contains("1 imports outside") && err.contains("_private_fn"), "{err}");
}

#[test]
fn set_not_named_in_osbundlelibraries_is_listed() {
    let (dir, ext) = setup("kpi-undecl");
    importer(&ext, "B", "com.test.b", vec!["_public_fn"], &[]);
    assert_eq!(non_kpi(&cfg(&dir, &ext, "com.test.b")), ["   com.test.b _public_fn: in com.apple.kpi.test, not in OSBundleLibraries"]);
}

#[test]
fn a_dependencys_export_passes() {
    let (dir, ext) = setup("kpi-dep");
    importer(&ext, "B", "com.test.b", vec!["_foo", "_public_fn"], &["com.test.a", "com.apple.kpi.test"]);
    let mut c = cfg(&dir, &ext, "com.test.b");
    c.kpi_error = true;
    link(&c).unwrap();
}

#[test]
fn export_of_a_library_of_a_library_passes() {
    // kmutil searches the whole dependency graph: Apple's IOAHCIBlockStorage relies on it
    let (dir, ext) = setup("kpi-indirect");
    importer(&ext, "B", "com.test.b", vec![], &["com.test.a"]);
    importer(&ext, "C", "com.test.c", vec!["_foo", "_public_fn"], &["com.test.b"]);
    assert_eq!(non_kpi(&cfg(&dir, &ext, "com.test.c")), Vec::<String>::new());
}

#[test]
fn whole_kernel_library_allows_any_kernel_symbol() {
    let (dir, ext) = setup("kpi-kernel");
    importer(&ext, "B", "com.test.b", vec!["_private_fn"], &["com.apple.kernel"]);
    assert_eq!(non_kpi(&cfg(&dir, &ext, "com.test.b")), Vec::<String>::new());
}

#[test]
fn unresolved_symbols_are_not_listed_twice() {
    let (dir, ext) = setup("kpi-unres");
    importer(&ext, "B", "com.test.b", vec!["_nope"], &[]);
    assert_eq!(non_kpi(&cfg(&dir, &ext, "com.test.b")), Vec::<String>::new());
}
