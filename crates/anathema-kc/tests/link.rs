mod support;

use anathema_kc::{link, Config};
use anathema_media::plist::{self, Value};
use std::fs;
use std::path::{Path, PathBuf};
use support::*;

const BASE: u64 = 0xffff_ff80_0200_0000;

fn rd64(b: &[u8], o: usize) -> u64 {
    u64::from_le_bytes(b[o..o + 8].try_into().unwrap())
}
fn rd32(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes(b[o..o + 4].try_into().unwrap())
}

/// Writes `<root>/<name>.kext` with an Info.plist and, when given, Contents/MacOS/<name>.
fn bundle(root: &Path, name: &str, id: &str, exe: Option<&[u8]>, libs: &[&str], extra: &str) -> PathBuf {
    let dir = root.join(format!("{name}.kext"));
    fs::create_dir_all(dir.join("Contents/MacOS")).unwrap();
    let libs: String = libs.iter().map(|l| format!("<key>{l}</key><string>1.0</string>")).collect();
    let exe_key = if exe.is_some() { format!("<key>CFBundleExecutable</key><string>{name}</string>") } else { String::new() };
    let info = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<plist version=\"1.0\"><dict><key>CFBundleIdentifier</key><string>{id}</string>{exe_key}<key>OSBundleLibraries</key><dict>{libs}</dict>{extra}</dict></plist>\n"
    );
    fs::write(dir.join("Contents/Info.plist"), info).unwrap();
    if let Some(bin) = exe {
        fs::write(dir.join("Contents/MacOS").join(name), bin).unwrap();
    }
    dir
}

fn kernel(dir: &Path) -> PathBuf {
    let k = build_kext(&KextSpec { exports: vec![("_kernel_fn", 0xffff_ff80_0010_0000)], ..Default::default() });
    let p = dir.join("kernel");
    fs::write(&p, k).unwrap();
    p
}

fn cfg(dir: &Path, ext: Vec<PathBuf>, roots: &[&str]) -> Config {
    Config {
        kernel: kernel(dir),
        ext,
        base: BASE,
        roots: roots.iter().map(|s| s.to_string()).collect(),
        ..Default::default()
    }
}

/// Offset in the xkc.bin file of image offset `at` in the kext loaded at `load`.
fn at(load: u64, at: u64) -> usize {
    (64 + load - BASE + at) as usize
}

fn map_load(map: &str, id: &str) -> u64 {
    let line = map.lines().find(|l| l.starts_with(&format!("{id} "))).expect("kext in map");
    u64::from_str_radix(line.split(' ').nth(1).unwrap().trim_start_matches("0x"), 16).unwrap()
}

fn infos(xkc: &[u8]) -> Vec<Value> {
    let off = rd64(xkc, 24) as usize + 64;
    let len = rd64(xkc, 32) as usize;
    let text = std::str::from_utf8(&xkc[off..off + len - 1]).unwrap();
    plist::parse(text).unwrap().get("_PrelinkInfoDictionary").unwrap().as_array().unwrap().to_vec()
}

fn info_for<'a>(all: &'a [Value], id: &str) -> &'a Value {
    all.iter().find(|v| v.get("CFBundleIdentifier").and_then(Value::as_str) == Some(id)).expect("record")
}

fn spec_a() -> KextSpec {
    KextSpec { exports: vec![("_foo", 0x1010)], data: vec![0; 0x200], kmod_info_at: Some(0x4000), ..Default::default() }
}

fn spec_b(imports: Vec<&'static str>) -> KextSpec {
    KextSpec { imports, data: vec![0; 0x200], kmod_info_at: Some(0x4000), ..Default::default() }
}

#[test]
fn links_two_kexts_and_resolves_dependency() {
    let dir = temp_dir("dep");
    let ext = dir.join("ext");
    bundle(&ext, "A", "com.test.a", Some(&build_kext(&spec_a())), &[], "");
    let mut b = spec_b(vec!["_foo", "_kernel_fn"]);
    b.data[0x08..0x10].copy_from_slice(&8u64.to_le_bytes());
    b.ext_relocs = vec![(0x4008, b.import_index("_foo"), 0, 3, false), (0x4010, b.import_index("_kernel_fn"), 0, 3, false)];
    bundle(&ext, "B", "com.test.b", Some(&build_kext(&b)), &["com.test.a"], "");
    let out = link(&cfg(&dir, vec![ext], &["com.test.b"])).unwrap();
    let (la, lb) = (map_load(&out.map, "com.test.a"), map_load(&out.map, "com.test.b"));
    assert_eq!(la, BASE, "dependencies link first");
    assert_eq!(lb, BASE + 0x8000);
    assert_eq!(rd64(&out.xkc, at(lb, 0x4008)), la + 0x1010 + 8, "S + addend");
    assert_eq!(rd64(&out.xkc, at(lb, 0x4010)), 0xffff_ff80_0010_0000, "kernel symbol");
}

#[test]
fn branch_reloc_is_pc_relative() {
    let dir = temp_dir("branch");
    let ext = dir.join("ext");
    bundle(&ext, "A", "com.test.a", Some(&build_kext(&spec_a())), &[], "");
    let mut b = spec_b(vec!["_foo"]);
    b.text = vec![0xe8, 0, 0, 0, 0, 0xc3];
    b.ext_relocs = vec![(0x1001, b.import_index("_foo"), 2, 2, true)];
    bundle(&ext, "B", "com.test.b", Some(&build_kext(&b)), &["com.test.a"], "");
    let out = link(&cfg(&dir, vec![ext], &["com.test.b"])).unwrap();
    let (la, lb) = (map_load(&out.map, "com.test.a"), map_load(&out.map, "com.test.b"));
    let got = i32::from_le_bytes(out.xkc[at(lb, 0x1001)..at(lb, 0x1001) + 4].try_into().unwrap()) as i64;
    assert_eq!(got, (la + 0x1010) as i64 - (lb + 0x1001 + 4) as i64);
}

#[test]
fn local_reloc_adds_load_address() {
    let dir = temp_dir("local");
    let ext = dir.join("ext");
    let mut a = spec_a();
    a.data[0x10..0x18].copy_from_slice(&0x1234u64.to_le_bytes());
    a.local_relocs = vec![0x4010];
    bundle(&ext, "A", "com.test.a", Some(&build_kext(&a)), &[], "");
    let out = link(&cfg(&dir, vec![ext], &["com.test.a"])).unwrap();
    assert_eq!(rd64(&out.xkc, at(BASE, 0x4010)), BASE + 0x1234);
}

#[test]
fn unresolved_symbol_points_at_stub_and_is_reported() {
    let dir = temp_dir("unres");
    let ext = dir.join("ext");
    let mut b = spec_b(vec!["_nope"]);
    b.ext_relocs = vec![(0x4008, b.import_index("_nope"), 0, 3, false)];
    bundle(&ext, "B", "com.test.b", Some(&build_kext(&b)), &[], "");
    let out = link(&cfg(&dir, vec![ext], &["com.test.b"])).unwrap();
    let total = rd64(&out.xkc, 16);
    assert_eq!(rd64(&out.xkc, at(BASE, 0x4008)), BASE + total + 0x80000 + 0x1800);
    let text = out.report.to_string();
    assert!(text.contains("UNRESOLVED symbols (1):\n   _nope ['com.test.b']\n"), "{text}");
}

/// The checks that search this list must see the last symbol and the last kext too
#[test]
fn every_unresolved_symbol_and_kext_is_reported() {
    let dir = temp_dir("unres-many");
    let ext = dir.join("ext");
    let names: Vec<&'static str> = (0..45).map(|i| &*format!("_nope{i:02}").leak()).collect();
    let mut b = spec_b(names.clone());
    b.ext_relocs = names.iter().map(|n| (0x4008, b.import_index(n), 0, 3, false)).collect();
    bundle(&ext, "B", "com.test.b", Some(&build_kext(&b)), &[], "");
    let mut last = spec_b(vec!["_nope44"]);
    last.ext_relocs = vec![(0x4008, last.import_index("_nope44"), 0, 3, false)];
    for id in ["c", "d", "e"] {
        bundle(&ext, id, &format!("com.test.{id}"), Some(&build_kext(&last)), &[], "");
    }
    let out = link(&cfg(&dir, vec![ext], &["com.test.b", "com.test.c", "com.test.d", "com.test.e"])).unwrap();
    let text = out.report.to_string();
    assert!(text.contains("UNRESOLVED symbols (45):\n"), "{text}");
    assert!(text.contains("   _nope44 ['com.test.b', 'com.test.c', 'com.test.d', 'com.test.e']\n"), "{text}");
}

#[test]
fn kmod_info_gets_each_kexts_own_size() {
    let dir = temp_dir("kmod");
    let ext = dir.join("ext");
    let a = spec_a();
    let b = KextSpec { data: vec![0; 0x4100], ..spec_b(vec![]) };
    let (abin, bbin) = (build_kext(&a), build_kext(&b));
    bundle(&ext, "A", "com.test.a", Some(&abin), &[], "");
    bundle(&ext, "B", "com.test.b", Some(&bbin), &["com.test.a"], "");
    let out = link(&cfg(&dir, vec![ext], &["com.test.b"])).unwrap();
    for (id, bin, size) in [("com.test.a", &abin, 0x8000u64), ("com.test.b", &bbin, 0xc000)] {
        let load = map_load(&out.map, id);
        let hdr_size = 32 + rd32(bin, 20) as u64;
        let k = at(load, 0x4000 + 156);
        assert_eq!((rd64(&out.xkc, k), rd64(&out.xkc, k + 8), rd64(&out.xkc, k + 16)), (load, size, hdr_size), "{id}");
        // third segment command is __LINKEDIT: vmaddr = load + own size, the rest zero
        let lc = 32 + 2 * (72 + 80);
        assert_eq!(rd64(&out.xkc, at(load, lc as u64 + 24)), load + size, "{id} linkedit");
        assert_eq!(rd32(&out.xkc, at(load, 24)) & 0x8000_0000, 0x8000_0000, "{id} MH_DYLIB_IN_CACHE");
        // LC_SYMTAB pointed into that linkedit: emptied, or XNU's panic backtrace reads past the image
        let (mut off, mut seen) = (32u64, false);
        for _ in 0..rd32(&out.xkc, at(load, 16)) {
            let (c, s) = (rd32(&out.xkc, at(load, off)), rd32(&out.xkc, at(load, off + 4)));
            if c == 2 {
                seen = true;
                assert_eq!((rd64(&out.xkc, at(load, off + 8)), rd64(&out.xkc, at(load, off + 16))), (0, 0), "{id} LC_SYMTAB");
            }
            off += s as u64;
        }
        assert!(seen, "{id}: test kext has no LC_SYMTAB");
    }
}

#[test]
fn header_layout() {
    let dir = temp_dir("hdr");
    let ext = dir.join("ext");
    bundle(&ext, "A", "com.test.a", Some(&build_kext(&spec_a())), &[], "");
    let out = link(&cfg(&dir, vec![ext.clone()], &["com.test.a"])).unwrap();
    let x = &out.xkc;
    let (magic, base, total, poff, plen, cc_start, cc_kmod, blen) =
        (rd64(x, 0), rd64(x, 8), rd64(x, 16), rd64(x, 24), rd64(x, 32), rd64(x, 40), rd64(x, 48), rd64(x, 56));
    assert_eq!((magic, base, total, poff), (0x434b_5841_4e41, BASE, 0x8000, 0x8000));
    assert_eq!((cc_start, cc_kmod), (0, 0));
    assert_eq!(blen, poff + 0x80000 + 0x2000);
    assert_eq!(x.len() as u64, 64 + blen);
    let p = &x[64 + poff as usize..64 + (poff + plen) as usize];
    assert!(p.starts_with(b"<?xml version=\"1.0\""));
    assert_eq!(p.last(), Some(&0));
    assert_eq!(out.map, format!("com.test.a {BASE:#x} 0x8000 {}\n", ext.join("A.kext").join("Contents").join("MacOS").join("A").display()));
    let text = out.report.to_string();
    assert!(text.starts_with("kexts selected: 1 (with code: 1)\nblock 0x8000 bytes, plist "), "{text}");
    assert!(text.contains("relocs: {'ext64': 0, 'branch': 0, 'rebase': 0}\ncorecrypto start 0x0 kmod 0x0\n"), "{text}");
}

/// The loader writes into the last 8 KB of the plist's room: a plist that reached into it was cut off, and the kernel, which then
/// could not read it, started without a single kext.
#[test]
fn plist_leaves_the_loaders_8_kb() {
    let dir = temp_dir("plistmax");
    let ext = dir.join("ext");
    let with = |pad: usize| {
        let extra = format!("<key>Pad</key><string>{}</string>", "x".repeat(pad));
        bundle(&ext, "A", "com.test.a", Some(&build_kext(&spec_a())), &[], &extra);
        link(&cfg(&dir, vec![ext.clone()], &["com.test.a"]))
    };
    let empty = rd64(&with(0).unwrap().xkc, 32) as usize;
    let longest = with(0x7e000 - empty).unwrap().xkc;
    assert_eq!(rd64(&longest, 32), 0x7e000);
    let err = with(0x7e000 - empty + 1).unwrap_err().to_string();
    assert!(err.contains("room for 0x7e000"), "{err}");
}

#[test]
fn prelink_keys_and_codeless_and_strip_edit_plist() {
    let dir = temp_dir("plist");
    let ext = dir.join("ext");
    bundle(
        &ext,
        "A",
        "com.test.a",
        Some(&build_kext(&spec_a())),
        &[],
        "<key>Drop</key><string>x</string><key>IOKitPersonalities</key><dict><key>Keep</key><dict/><key>Gone</key><dict/></dict>\
         <key>IOKitPersonalities_x86_64</key><dict><key>Gone</key><dict/></dict>",
    );
    bundle(&ext, "C", "com.test.c", Some(&build_kext(&spec_a())), &[], "<key>IOKitPersonalities</key><dict/>");
    bundle(&ext, "R", "com.test.r", None, &[], "<key>OSKernelResource</key><true/>");
    let mut c = cfg(&dir, vec![ext], &["com.test.a", "com.test.c"]);
    c.codeless = vec!["com.test.c".into()];
    c.strip = vec![("com.test.a".into(), "Drop".into())];
    c.drop_personality = vec![("com.test.a".into(), "Gone".into())];
    c.set_true = vec![("com.test.a".into(), "OSBundleRequired".into())];
    c.personality_string = vec![("com.test.a".into(), "Keep".into(), "HIDDefaultBehavior".into(), "".into())];
    let out = link(&c).unwrap();
    let all = infos(&out.xkc);
    assert_eq!(all.len(), 3, "roots plus the kernel resource");
    let a = info_for(&all, "com.test.a");
    assert!(a.get("Drop").is_none());
    for key in ["IOKitPersonalities", "IOKitPersonalities_x86_64"] {
        assert!(a.get(key).expect(key).get("Gone").is_none(), "{key}");
    }
    let keep = a.get("IOKitPersonalities").unwrap().get("Keep").expect("Keep");
    assert_eq!(keep.get("HIDDefaultBehavior").and_then(Value::as_str), Some(""));
    assert_eq!(a.get("OSBundleRequired").and_then(Value::as_bool), Some(true));
    assert_eq!(a.get("_PrelinkBundlePath").and_then(Value::as_str), Some("/System/Library/Extensions/A.kext"));
    assert_eq!(a.get("_PrelinkExecutableRelativePath").and_then(Value::as_str), Some("Contents/MacOS/A"));
    assert_eq!(a.get("_PrelinkExecutableLoadAddr").and_then(Value::as_int), Some(BASE as i64));
    assert_eq!(a.get("_PrelinkExecutableSize").and_then(Value::as_int), Some(0x8000));
    assert_eq!(a.get("_PrelinkKmodInfo").and_then(Value::as_int), Some((BASE + 0x4000) as i64));
    let cr = info_for(&all, "com.test.c");
    assert!(cr.get("CFBundleExecutable").is_none() && cr.get("IOKitPersonalities").is_none());
    assert!(cr.get("_PrelinkExecutableLoadAddr").is_none());
    assert!(info_for(&all, "com.test.r").get("_PrelinkExecutableLoadAddr").is_none());
    assert!(!out.map.contains("com.test.c"));
}

#[test]
fn undefer_drops_iomatchdefer_from_the_named_bundle_only() {
    let dir = temp_dir("undefer");
    let ext = dir.join("ext");
    let p = "<key>IOKitPersonalities</key><dict><key>Kbd</key><dict><key>IOMatchDefer</key><true/><key>IOProviderClass</key><string>IOUSBHostInterface</string></dict></dict>";
    bundle(&ext, "A", "com.test.a", Some(&build_kext(&spec_a())), &[], p);
    bundle(&ext, "C", "com.test.c", Some(&build_kext(&spec_a())), &[], p);
    let mut c = cfg(&dir, vec![ext], &["com.test.a", "com.test.c"]);
    c.undefer = vec!["com.test.a".into()];
    let all = infos(&link(&c).unwrap().xkc);
    let kbd = |id: &str| info_for(&all, id).get("IOKitPersonalities").and_then(|p| p.get("Kbd")).cloned().unwrap();
    assert!(kbd("com.test.a").get("IOMatchDefer").is_none());
    assert_eq!(kbd("com.test.a").get("IOProviderClass").and_then(Value::as_str), Some("IOUSBHostInterface"));
    assert_eq!(kbd("com.test.c").get("IOMatchDefer").and_then(Value::as_bool), Some(true));
}

#[test]
fn prefer_last_takes_bundle_from_last_ext() {
    let dir = temp_dir("prefer");
    let (e1, e2) = (dir.join("e1"), dir.join("e2"));
    bundle(&e1, "A", "com.test.a", Some(&build_kext(&spec_a())), &[], "<key>From</key><string>first</string>");
    bundle(&e2, "A", "com.test.a", Some(&build_kext(&spec_a())), &[], "<key>From</key><string>last</string>");
    let first = link(&cfg(&dir, vec![e1.clone(), e2.clone()], &["com.test.a"])).unwrap();
    assert_eq!(info_for(&infos(&first.xkc), "com.test.a").get("From").and_then(Value::as_str), Some("first"));
    let mut c = cfg(&dir, vec![e1, e2], &["com.test.a"]);
    c.prefer_last = vec!["com.test.a".into()];
    let last = link(&c).unwrap();
    assert_eq!(info_for(&infos(&last.xkc), "com.test.a").get("From").and_then(Value::as_str), Some("last"));
}

#[test]
fn unhandled_reloc_kind_is_an_error() {
    let dir = temp_dir("badreloc");
    let ext = dir.join("ext");
    let mut b = spec_b(vec!["_kernel_fn"]);
    b.ext_relocs = vec![(0x4008, b.import_index("_kernel_fn"), 1, 2, false)];
    bundle(&ext, "B", "com.test.b", Some(&build_kext(&b)), &[], "");
    let err = link(&cfg(&dir, vec![ext], &["com.test.b"])).unwrap_err().to_string();
    assert_eq!(err, "unhandled ext reloc (1, 2, 0) in com.test.b");
}

#[test]
fn reserved_slot_names_parse() {
    use anathema_kc::link::reserved_slot_class;
    assert_eq!(reserved_slot_class("__ZN17IOHIDEventService28_RESERVEDIOHIDEventService14Ev").as_deref(), Some("IOHIDEventService"));
    assert_eq!(reserved_slot_class("__ZN11IOHIDDevice22_RESERVEDIOHIDDevice12Ev").as_deref(), Some("IOHIDDevice"));
    assert_eq!(reserved_slot_class("__ZN11IOHIDDevice5startEP9IOService"), None);
    assert_eq!(reserved_slot_class("__ZN11IOHIDDevice21_RESERVEDIOHIDDeviceXEv"), None);
    assert_eq!(reserved_slot_class("__ZN11IOHIDDevice20_RESERVEDIOServiceX1Ev"), None);
    assert_eq!(reserved_slot_class("_foo"), None);
}

#[test]
fn reserved_vtable_slot_takes_the_parent_class_entry() {
    let dir = temp_dir("reserved");
    let ext = dir.join("ext");
    // parent: vtable of HBase at 0x4100 (two header words, then slots), slot 1 now a real method at 0x1020
    let mut a = spec_a();
    a.exports.push(("__ZTV5HBase", 0x4100));
    a.data[0x110..0x118].copy_from_slice(&0x1010u64.to_le_bytes());
    a.data[0x118..0x120].copy_from_slice(&0x1020u64.to_le_bytes());
    a.local_relocs = vec![0x4110, 0x4118];
    bundle(&ext, "A", "com.test.a", Some(&build_kext(&a)), &[], "");
    // child: its own vtable at 0x4200 still names HBase's old padding method in slot 1
    let mut b = spec_b(vec!["_foo", "__ZN5HBase15_RESERVEDHBase0Ev"]);
    b.locals.push(("__ZTV6HChild", 0x4200));
    b.ext_relocs = vec![
        (0x4210, b.import_index("_foo"), 0, 3, false),
        (0x4218, b.import_index("__ZN5HBase15_RESERVEDHBase0Ev"), 0, 3, false),
    ];
    bundle(&ext, "B", "com.test.b", Some(&build_kext(&b)), &["com.test.a"], "");
    let out = link(&cfg(&dir, vec![ext], &["com.test.b"])).unwrap();
    let (la, lb) = (map_load(&out.map, "com.test.a"), map_load(&out.map, "com.test.b"));
    assert_eq!(rd64(&out.xkc, at(lb, 0x4210)), la + 0x1010);
    assert_eq!(rd64(&out.xkc, at(lb, 0x4218)), la + 0x1020, "slot 1 comes from HBase's vtable");
    let text = out.report.to_string();
    assert!(!text.contains("UNRESOLVED"), "{text}");
    assert!(text.contains("reserved vtable slots filled from the parent class: 1 (1 symbols)"), "{text}");
}

/// Base (three methods) in one kext; Mid overrides slot 1 and Leaf derives from Mid in another. Both name Base's methods
/// for everything they don't define, as a compiler does when Mid's header hides the override.
#[test]
fn inherited_vtable_slot_takes_the_direct_parents_override() {
    let dir = temp_dir("inherited");
    let ext = dir.join("ext");
    let mut a = spec_a();
    a.exports = vec![
        ("__ZTV4Base", 0x4100), ("__ZN4Base10gMetaClassE", 0x4180), ("__ZNK4Base7releaseEv", 0x1010), ("__ZN4Base4freeEv", 0x1020),
        ("__ZTV3Mid", 0x4140), ("__ZN3Mid10superClassE", 0x4190), ("__ZN3Mid10gMetaClassE", 0x4198), ("__ZNK3Mid7releaseEv", 0x1030),
    ];
    for (at, v) in [(0x110, 0x1010u64), (0x118, 0x1020), (0x150, 0x1030), (0x158, 0x1020), (0x190, 0x4180)] {
        a.data[at..at + 8].copy_from_slice(&v.to_le_bytes());
    }
    a.local_relocs = vec![0x4110, 0x4118, 0x4150, 0x4158, 0x4190];
    bundle(&ext, "A", "com.test.a", Some(&build_kext(&a)), &[], "");

    let mut b = spec_b(vec!["__ZNK4Base7releaseEv", "__ZN4Base4freeEv", "__ZN3Mid10gMetaClassE"]);
    // Kid : Mid defines slot 1 itself; Baby : Kid is named so that it sorts before its parent
    b.locals = vec![
        ("__ZTV3Kid", 0x4040), ("__ZN3Kid10superClassE", 0x40c0), ("__ZN3Kid10gMetaClassE", 0x40c8), ("__ZN3Kid4freeEv", 0x1040),
        ("__ZTV4Baby", 0x4080), ("__ZN4Baby10superClassE", 0x40d0), ("__ZN4Baby10gMetaClassE", 0x40d8),
    ];
    b.data[0x58..0x60].copy_from_slice(&0x1040u64.to_le_bytes());
    b.data[0xd0..0xd8].copy_from_slice(&0x40c8u64.to_le_bytes());
    b.local_relocs = vec![0x4058, 0x40d0];
    let (rel, free, meta) = (b.import_index("__ZNK4Base7releaseEv"), b.import_index("__ZN4Base4freeEv"), b.import_index("__ZN3Mid10gMetaClassE"));
    b.ext_relocs = vec![
        (0x4050, rel, 0, 3, false),
        (0x40c0, meta, 0, 3, false),
        (0x4090, rel, 0, 3, false),
        (0x4098, free, 0, 3, false),
        (0x4120, rel, 0, 3, false), // a pointer outside any vtable stays as bound
    ];
    bundle(&ext, "B", "com.test.b", Some(&build_kext(&b)), &["com.test.a"], "");
    let out = link(&cfg(&dir, vec![ext], &["com.test.b"])).unwrap();
    let (la, lb) = (map_load(&out.map, "com.test.a"), map_load(&out.map, "com.test.b"));
    let slot = |a: u64| rd64(&out.xkc, at(lb, a));
    assert_eq!(slot(0x4050), la + 0x1030, "Kid's release is Mid's, not Base's");
    assert_eq!(slot(0x4058), lb + 0x1040, "Kid's own method stays");
    assert_eq!(slot(0x4090), la + 0x1030, "Baby's release is Mid's, through Kid");
    assert_eq!(slot(0x4098), lb + 0x1040, "Baby's free is Kid's, in the same kext");
    assert_eq!(slot(0x4120), la + 0x1010);
    assert_eq!(rd64(&out.xkc, at(la, 0x4150)), la + 0x1030);
    let text = out.report.to_string();
    assert!(text.contains("vtable slots given the parent class's method: 3 in com.test.b"), "{text}");
}

/// The parent class is in the kernel; a slot the parent leaves pure keeps what the kext bound.
#[test]
fn inherited_vtable_slot_takes_a_kernel_parents_override() {
    let dir = temp_dir("inherited-kernel");
    let ext = dir.join("ext");
    let mut b = spec_b(vec!["_old", "__ZN5KBase10gMetaClassE", "__ZN3Kid4lostEv"]);
    b.locals = vec![("__ZTV3Kid", 0x4040), ("__ZN3Kid10superClassE", 0x40c0)];
    let (old, meta, lost) = (b.import_index("_old"), b.import_index("__ZN5KBase10gMetaClassE"), b.import_index("__ZN3Kid4lostEv"));
    b.ext_relocs = vec![(0x4050, old, 0, 3, false), (0x4058, old, 0, 3, false), (0x4060, lost, 0, 3, false), (0x4068, old, 0, 3, false), (0x40c0, meta, 0, 3, false)];
    bundle(&ext, "B", "com.test.b", Some(&build_kext(&b)), &[], "");
    let cfg = cfg(&dir, vec![ext], &["com.test.b"]);
    let mut k = KextSpec {
        exports: vec![("_old", 0x1100), ("_new", 0x1200), ("___cxa_pure_virtual", 0x1300), ("__ZTV5KBase", 0x4000), ("__ZN5KBase10gMetaClassE", 0x4100)],
        data: vec![0; 0x200],
        ..Default::default()
    };
    for (at, v) in [(0x10, 0x1200u64), (0x18, 0x1300), (0x20, 0x1200)] {
        k.data[at..at + 8].copy_from_slice(&v.to_le_bytes());
    }
    fs::write(&cfg.kernel, build_kext(&k)).unwrap();
    let out = link(&cfg).unwrap();
    let slot = |a: u64| rd64(&out.xkc, at(BASE, a));
    assert_eq!(slot(0x4050), 0x1200, "the kernel class's own override");
    assert_eq!(slot(0x4058), 0x1100, "the parent has none");
    assert_ne!(slot(0x4060), 0x1200, "a method the kext declares and lacks is not papered over");
    assert!(out.missing.contains_key("__ZN3Kid4lostEv"));
    assert_eq!(slot(0x4068), 0x1100, "past the end of the parent's table");
}

#[test]
fn inheritance_stops_at_either_vtable_boundary() {
    // Move either next symbol by one word to test each limit independently.
    for (child_end, parent_end, expected) in [
        (0x4068, 0x4028, 0x1100),
        (0x4070, 0x4028, 0x1100),
        (0x4068, 0x4030, 0x1100),
        (0x4070, 0x4030, 0x1200),
    ] {
        let dir = temp_dir("disjoint-adjacent");
        let ext = dir.join("ext");
        let mut b = spec_b(vec!["_old", "__ZN5KBase10gMetaClassE"]);
        b.kmod_info_at = Some(0x4100);
        b.locals = vec![("__ZTV3Kid", 0x4040), ("__ZN3Kid10superClassE", 0x40c0), ("_child_global", child_end)];
        let (old, meta) = (b.import_index("_old"), b.import_index("__ZN5KBase10gMetaClassE"));
        b.ext_relocs = vec![(0x4050, old, 0, 3, false), (0x4058, old, 0, 3, false), (0x4060, old, 0, 3, false), (0x4068, old, 0, 3, false), (0x40c0, meta, 0, 3, false)];
        bundle(&ext, "B", "com.test.b", Some(&build_kext(&b)), &[], "");
        let cfg = cfg(&dir, vec![ext], &["com.test.b"]);
        let mut k = KextSpec {
            exports: vec![("_old", 0x1100), ("_new", 0x1200), ("___cxa_pure_virtual", 0x1300), ("__ZTV5KBase", 0x4000), ("_parent_global", parent_end), ("__ZN5KBase10gMetaClassE", 0x4100)],
            data: vec![0; 0x200],
            ..Default::default()
        };
        for (at, v) in [(0x10, 0x1200u64), (0x18, 0x1300), (0x20, 0x1200), (0x28, 0x1200)] {
            k.data[at..at + 8].copy_from_slice(&v.to_le_bytes());
        }
        fs::write(&cfg.kernel, build_kext(&k)).unwrap();
        let out = link(&cfg).unwrap();
        let slot = |a: u64| rd64(&out.xkc, at(BASE, a));
        assert_eq!(slot(0x4050), 0x1200, "the kernel class's own override");
        assert_eq!(slot(0x4058), 0x1100, "the parent has none");
        assert!(out.missing.is_empty());
        assert_eq!(slot(0x4060), 0x1200);
        assert_eq!(slot(0x4068), expected, "ends {child_end:#x} and {parent_end:#x}");
    }
}

#[test]
fn acpi_legacy_platform_slots_use_kernel_dt_overrides_only_for_anathema() {
    let slots = [
        "__ZN16IOPlatformExpert26_RESERVEDIOPlatformExpert5Ev",
        "__ZN16IOPlatformExpert26_RESERVEDIOPlatformExpert6Ev",
    ];
    let methods = [
        ("__ZN18IODTPlatformExpert13getTargetNameEPci", 0xffff_ff80_0010_0100),
        ("__ZN18IODTPlatformExpert14getProductNameEPci", 0xffff_ff80_0010_0200),
    ];
    for id in ["net.summyt.anathema.acpi", "com.test.other"] {
        let dir = temp_dir(id);
        let ext = dir.join("ext");
        let mut b = spec_b(slots.to_vec());
        b.ext_relocs = vec![
            (0x4008, b.import_index(slots[0]), 0, 3, false),
            (0x4010, b.import_index(slots[1]), 0, 3, false),
        ];
        bundle(&ext, "B", id, Some(&build_kext(&b)), &[], "");
        let cfg = cfg(&dir, vec![ext], &[id]);
        fs::write(&cfg.kernel, build_kext(&KextSpec { exports: methods.to_vec(), ..Default::default() })).unwrap();
        let out = link(&cfg).unwrap();
        for (i, (_, addr)) in methods.iter().enumerate() {
            let actual = rd64(&out.xkc, at(BASE, 0x4008 + i as u64 * 8));
            if id == "net.summyt.anathema.acpi" {
                assert_eq!(actual, *addr);
            } else {
                assert_ne!(actual, *addr);
            }
        }
    }
}
