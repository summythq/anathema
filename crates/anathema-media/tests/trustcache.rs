//! The build-time trust cache over a small synthetic system tree: which slices go in (m27aot outputs, unchanged
//! Apple binaries, dyld) and which stay out (our helpers, changed Apple binaries, unsigned files), the build errors,
//! and the kext's reader (tools/m27/kext/AnathemaAMFI/trustcache.c) answering call 95 from the file we write.

use anathema_media::trustcache::{self as tc, Class};
use sha1::Digest;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

const PAGE: usize = 4096;
// DER of OID 1.2.840.113635.100.6.22, the marker of Apple's software signing leaf certificates
const APPLE_OID: [u8; 11] = [0x06, 0x09, 0x2a, 0x86, 0x48, 0x86, 0xf7, 0x63, 0x64, 0x06, 0x16];

#[derive(Clone, Copy)]
struct Sig {
    adhoc: bool,
    /// None: no CMS blob; Some(false): a CMS without Apple's marker; Some(true): with it
    cms: Option<bool>,
    /// add a SHA-1 alternate CodeDirectory as well (older Apple signatures carry both)
    sha1_too: bool,
    ident: &'static str,
}
const ADHOC: Sig = Sig { adhoc: true, cms: None, sha1_too: false, ident: "com.apple.test" };
const APPLE: Sig = Sig { adhoc: false, cms: Some(true), sha1_too: false, ident: "com.apple.test" };

fn be(v: &mut Vec<u8>, x: u32) {
    v.extend_from_slice(&x.to_be_bytes());
}

fn code_dir(code: &[u8], ht: u8, flags: u32, ident: &str) -> Vec<u8> {
    let hs = if ht == 1 { 20 } else { 32 };
    let h = |d: &[u8]| -> Vec<u8> { if ht == 1 { sha1::Sha1::digest(d).to_vec() } else { sha2::Sha256::digest(d).to_vec() } };
    let ident = [ident.as_bytes(), b"\0"].concat();
    let ncode = code.len().div_ceil(PAGE);
    let hash_off = 88 + ident.len();
    let mut cd = vec![];
    be(&mut cd, 0xfade_0c02);
    be(&mut cd, (hash_off + ncode * hs) as u32);
    be(&mut cd, 0x20400);
    be(&mut cd, flags);
    be(&mut cd, hash_off as u32);
    be(&mut cd, 88);
    be(&mut cd, 0);
    be(&mut cd, ncode as u32);
    be(&mut cd, code.len() as u32);
    cd.extend_from_slice(&[hs as u8, ht, 27, 12]);
    cd.resize(88, 0);
    cd.extend_from_slice(&ident);
    for p in code.chunks(PAGE) {
        cd.extend(h(p));
    }
    cd
}

/// A thin x86_64 Mach-O with `fill` in its code, signed as `s`, and the cdhashes of its directories.
fn macho(fill: u8, s: Option<Sig>) -> (Vec<u8>, Vec<(u8, [u8; 20])>) {
    let mut b = vec![fill; 0x3000];
    let w32 = |b: &mut Vec<u8>, o: usize, v: u32| b[o..o + 4].copy_from_slice(&v.to_le_bytes());
    b[..0x200].fill(0);
    w32(&mut b, 0, 0xfeedfacf);
    w32(&mut b, 4, 0x0100_0007);
    w32(&mut b, 8, 3);
    w32(&mut b, 12, 2);
    let Some(s) = s else { return (b, vec![]) };
    // LC_CODE_SIGNATURE pointing at the end of the image; its size field is filled in by `macho_with`
    w32(&mut b, 16, 1);
    w32(&mut b, 20, 16);
    w32(&mut b, 32, 0x1d);
    w32(&mut b, 36, 16);
    let data_off = b.len() as u32;
    w32(&mut b, 40, data_off);
    macho_with(&b, s)
}

/// sign `img` (load command already in place, data_off = img.len())
fn macho_with(img: &[u8], s: Sig) -> (Vec<u8>, Vec<(u8, [u8; 20])>) {
    let cd = code_dir(img, 2, if s.adhoc { 2 } else { 0 }, s.ident);
    let mut blobs: Vec<(u32, Vec<u8>)> = vec![(0, cd.clone())];
    let mut ids = vec![(2u8, sha2::Sha256::digest(&cd)[..20].try_into().unwrap())];
    if s.sha1_too {
        let cd1 = code_dir(img, 1, if s.adhoc { 2 } else { 0 }, s.ident);
        ids.push((1, sha1::Sha1::digest(&cd1)[..20].try_into().unwrap()));
        blobs.push((0x1000, cd1));
    }
    let mut cms = vec![];
    be(&mut cms, 0xfade_0b01);
    let body: Vec<u8> = match s.cms {
        None => vec![],
        Some(apple) => [vec![0x30, 0x82, 0x01, 0x00], if apple { APPLE_OID.to_vec() } else { vec![0x06, 0x03, 0x55, 0x04, 0x03] }, vec![0xab; 40]].concat(),
    };
    be(&mut cms, 8 + body.len() as u32);
    cms.extend(body);
    blobs.push((0x10000, cms));
    let mut sb = vec![];
    be(&mut sb, 0xfade_0cc0);
    let total = 12 + 8 * blobs.len() + blobs.iter().map(|x| x.1.len()).sum::<usize>();
    be(&mut sb, total as u32);
    be(&mut sb, blobs.len() as u32);
    let mut off = 12 + 8 * blobs.len();
    for (t, x) in &blobs {
        be(&mut sb, *t);
        be(&mut sb, off as u32);
        off += x.len();
    }
    for (_, x) in &blobs {
        sb.extend_from_slice(x);
    }
    let mut out = img.to_vec();
    let n = sb.len() as u32;
    out[44..48].copy_from_slice(&n.to_le_bytes());
    // the size field is in the first page: hash again now that it is final
    if out[..PAGE] != img[..PAGE] {
        return macho_with(&out, s);
    }
    out.extend(sb);
    (out, ids)
}

/// a fat file of the given thin slices (x86_64 unless the cputype is changed by the caller)
fn fat(slices: &[(u32, &[u8])]) -> Vec<u8> {
    let mut f = vec![];
    be(&mut f, 0xcafe_babe);
    be(&mut f, slices.len() as u32);
    let mut off = 0x4000usize;
    let mut body = vec![];
    for (ct, s) in slices {
        be(&mut f, *ct);
        be(&mut f, 3);
        be(&mut f, off as u32);
        be(&mut f, s.len() as u32);
        be(&mut f, 14);
        body.push((off, *s));
        off = (off + s.len()).div_ceil(0x4000) * 0x4000;
    }
    for (o, s) in body {
        f.resize(o, 0);
        f.extend_from_slice(s);
    }
    f
}

struct Tree(PathBuf);
impl Tree {
    fn new(tag: &str) -> Tree {
        static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = N.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let d = std::env::temp_dir().join(format!("anx-tc-{tag}-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        Tree(d)
    }
    fn put(&self, rel: &str, data: &[u8]) {
        let p = self.0.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, data).unwrap();
    }
}
impl Drop for Tree {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn set(v: &[&str]) -> BTreeSet<String> {
    v.iter().map(|s| s.to_string()).collect()
}

fn class_of<'a>(rows: &'a [tc::Row], p: &str) -> Vec<&'a Class> {
    rows.iter().filter(|r| r.path == p).map(|r| &r.class).collect()
}

/// A payload aot/ folder: list.tsv (tree path, file) and the files; read back as the generator reads it
fn payload(outputs: &[(&str, &[u8])]) -> (Tree, tc::Aot) {
    let p = Tree::new("payload");
    let mut list = String::new();
    for (i, (rel, bytes)) in outputs.iter().enumerate() {
        let f = format!("out{i}.x86");
        p.put(&f, bytes);
        list.push_str(&format!("{rel}\t{f}\n"));
    }
    p.put("list.tsv", list.as_bytes());
    let aot = tc::read_aot(&p.0.join("list.tsv")).unwrap();
    (p, aot)
}

struct Sample {
    t: Tree,
    o: Tree,
    _p: Tree,
    aot: tc::Aot,
    want: Vec<(u8, [u8; 20])>,
    not: Vec<(u8, [u8; 20])>,
}

/// A tree with one of everything, the source tree it was built from and the payload's m27aot outputs, with the
/// cdhashes that must be listed and the ones that must not
fn sample() -> Sample {
    let t = Tree::new("sample");
    let o = Tree::new("orig");
    std::fs::create_dir_all(o.0.join("System/Library/CoreServices")).unwrap();
    let sig = |ident| Some(Sig { ident, ..ADHOC });
    let apple = |ident| Some(Sig { ident, ..APPLE });
    // Apple binaries our build patched and re-signed ad hoc under the original's identifier, with the original in each
    // layer build_root.py reads (system as an arm64e slice in a fat file, Rosetta cryptex, Data template)
    let (weak, weak_ids) = macho(0xa1, sig("com.apple.weakened"));
    o.put("usr/libexec/weakened", &fat(&[(0x0100_000c, &macho(0xb1, apple("com.apple.weakened")).0)]));
    let (ros, ros_ids) = macho(0xa2, sig("com.apple.ros"));
    o.put("System/Volumes/Preboot/Cryptexes/Rosetta/usr/lib/libros.dylib", &macho(0xb2, apple("com.apple.ros")).0);
    let (tpl, tpl_ids) = macho(0xa3, sig("com.apple.tpl"));
    o.put("System/Library/Templates/Data/Library/Apple/tpl", &macho(0xb3, apple("com.apple.tpl")).0);
    // an ad-hoc file at a path whose original has another identifier, and one whose "original" is only a symlink
    let (imp, imp_ids) = macho(0xa4, sig("com.apple.impostor"));
    o.put("usr/bin/impostor", &macho(0xb4, apple("com.apple.other")).0);
    let (lnk, lnk_ids) = macho(0xa5, sig("com.apple.test"));
    std::fs::create_dir_all(o.0.join("usr/bin")).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink("../../usr/libexec/weakened", o.0.join("usr/bin/linked")).unwrap();
    // the helper's path has an ad-hoc file in the source tree, not an Apple-signed one
    o.put("usr/local/bin/anathema-bootlog", &macho(0xb5, Some(ADHOC)).0);
    t.put("usr/libexec/weakened", &weak);
    t.put("usr/lib/libros.dylib", &ros);
    t.put("Library/Apple/tpl", &tpl);
    t.put("usr/bin/impostor", &imp);
    t.put("usr/bin/linked", &lnk);
    let (aot, aot_ids) = macho(0x11, Some(ADHOC));
    // m27aot outputs the install step moved aside, and replaced by a wrapper script that runs it from another path
    let (ksa, ksa_ids) = macho(0x12, sig("com.apple.KeyboardSetupAssistant"));
    let (ff, ff_ids) = macho(0x13, sig("com.apple.init_featureflags"));
    t.put("System/Library/CoreServices/KSA.app.disabled-by-anathema/Contents/MacOS/KSA", &ksa);
    t.put("usr/libexec/init_featureflags", b"#!/bin/sh\n/usr/libexec/init_featureflags.real; exit 0\n");
    t.put("usr/libexec/init_featureflags.real", &ff);
    let (p, aot_set) = payload(&[
        ("usr/libexec/airportd", &aot),
        ("System/Library/CoreServices/KSA.app/Contents/MacOS/KSA", &ksa),
        ("usr/libexec/init_featureflags", &ff),
    ]);
    let (dyld, dyld_ids) = macho(0x22, Some(APPLE));
    let (securityd, sec_ids) = macho(0x33, Some(Sig { sha1_too: true, ..APPLE }));
    let (helper, helper_ids) = macho(0x44, Some(ADHOC));
    let (thirdparty, tp_ids) = macho(0x55, Some(Sig { cms: Some(false), ..APPLE }));
    let (mut changed, changed_ids) = macho(0x66, Some(APPLE));
    changed[0x2000] ^= 1; // a patched page under Apple's signature
    let (unsigned, _) = macho(0x77, None);
    let (fat_x86, fat_ids) = macho(0x88, Some(APPLE));
    let (arm, _) = macho(0x99, Some(APPLE));
    t.put("usr/libexec/airportd", &aot);
    t.put("usr/lib/dyld", &dyld);
    t.put("usr/sbin/securityd", &securityd);
    t.put("usr/local/bin/anathema-bootlog", &helper);
    t.put("Applications/Third.app/Contents/MacOS/Third", &thirdparty);
    t.put("usr/lib/libchanged.dylib", &changed);
    t.put("usr/bin/unsigned", &unsigned);
    t.put("usr/lib/libfat.dylib", &fat(&[(0x0100_000c, &arm), (0x0100_0007, &fat_x86)]));
    t.put("usr/share/java/Klass.class", &[0xca, 0xfe, 0xba, 0xbe, 0, 0, 0, 0x34, 1, 2, 3]);
    t.put("System/Library/dyld/dyld_shared_cache_x86_64", b"dyld_v1  x86_64\0rest");
    #[cfg(unix)]
    std::os::unix::fs::symlink("../lib/dyld", t.0.join("usr/bin/dyld-link")).unwrap();
    let want = [aot_ids, ksa_ids, ff_ids, dyld_ids, sec_ids, fat_ids, weak_ids, ros_ids, tpl_ids].concat();
    let not = [helper_ids, tp_ids, changed_ids, imp_ids, lnk_ids].concat();
    Sample { t, o, _p: p, aot: aot_set, want, not }
}

#[test]
fn the_list_has_exactly_ours_and_apples_unchanged() {
    let Sample { t, o, aot, want, not, .. } = sample();
    let (entries, rows) = tc::build(t.0.as_path(), &aot, Some(o.0.as_path()), 3).unwrap();
    assert_eq!(class_of(&rows, "usr/libexec/airportd"), [&Class::M27aot]);
    // found by cdhash where the install step put them; their listed paths are reported
    assert_eq!(class_of(&rows, "System/Library/CoreServices/KSA.app.disabled-by-anathema/Contents/MacOS/KSA"), [&Class::M27aot]);
    assert_eq!(class_of(&rows, "usr/libexec/init_featureflags.real"), [&Class::M27aot]);
    assert_eq!(class_of(&rows, "System/Library/CoreServices/KSA.app/Contents/MacOS/KSA"), [&Class::Out("m27aot path not in the tree (moved or removed by the install step)")]);
    assert_eq!(class_of(&rows, "usr/libexec/init_featureflags"), [&Class::Out("m27aot path holds no Mach-O (replaced by the install step)")]);
    assert_eq!(class_of(&rows, "usr/lib/dyld"), [&Class::Apple]);
    assert_eq!(class_of(&rows, "usr/sbin/securityd"), [&Class::Apple]);
    assert_eq!(class_of(&rows, "usr/lib/libfat.dylib"), [&Class::Apple], "only the x86_64 slice of a fat file");
    for p in ["usr/libexec/weakened", "usr/lib/libros.dylib", "Library/Apple/tpl"] {
        assert_eq!(class_of(&rows, p), [&Class::ApplePatched], "{p}");
    }
    assert_eq!(class_of(&rows, "usr/local/bin/anathema-bootlog"), [&Class::Out("ad hoc, no Apple original at this path (our own)")]);
    assert_eq!(class_of(&rows, "usr/bin/linked"), [&Class::Out("ad hoc, no Apple original at this path (our own)")]);
    assert_eq!(class_of(&rows, "usr/bin/impostor"), [&Class::Out("ad hoc, its Apple original has another identifier")]);
    assert_eq!(class_of(&rows, "Applications/Third.app/Contents/MacOS/Third"), [&Class::Out("signed, but not by Apple")]);
    assert_eq!(class_of(&rows, "usr/lib/libchanged.dylib"), [&Class::Out("signature does not match the file")]);
    assert_eq!(class_of(&rows, "usr/bin/unsigned"), [&Class::Out("unsigned")]);
    for p in ["usr/share/java/Klass.class", "System/Library/dyld/dyld_shared_cache_x86_64", "usr/bin/dyld-link"] {
        assert!(class_of(&rows, p).is_empty(), "{p} is not a Mach-O slice we look at");
    }
    let got: BTreeSet<[u8; 20]> = entries.iter().map(|e| e.cdhash).collect();
    for (_, h) in &want {
        assert!(got.contains(h), "missing {}", anathema_media::hash::hex(h));
    }
    for (_, h) in &not {
        assert!(!got.contains(h), "listed {}", anathema_media::hash::hex(h));
    }
    // securityd's SHA-1 directory is listed too, with its own hash type
    assert_eq!(entries.len(), 10);
    assert!(entries.iter().any(|e| e.hash_type == tc::HASH_SHA1 && e.flags == tc::FLAG_APPLE));
    assert_eq!(entries.iter().filter(|e| e.flags == tc::FLAG_M27AOT).count(), 3);
    assert_eq!(entries.iter().filter(|e| e.flags == tc::FLAG_APPLE_PATCHED).count(), 3);

    // deterministic: another run (other thread count) gives the same file
    let u = tc::parse_uuid("01234567-89AB-CDEF-0123-456789ABCDEF").unwrap();
    let a = tc::encode(&u, &entries).unwrap();
    let (e2, _) = tc::build(t.0.as_path(), &aot, Some(o.0.as_path()), 1).unwrap();
    assert_eq!(a, tc::encode(&u, &e2).unwrap());
    let rep = tc::report(&rows);
    assert!(rep.lines().any(|l| l.starts_with("usr/libexec/airportd\t0\tm27aot\t2:")), "{rep}");
    assert!(rep.lines().any(|l| l.starts_with("usr/libexec/weakened\t0\tapple-patched\t2:")), "{rep}");

    // without a source tree nothing ad hoc but m27aot's is listed
    let (e3, rows) = tc::build(t.0.as_path(), &aot, None::<&Path>, 2).unwrap();
    assert_eq!(class_of(&rows, "usr/libexec/weakened"), [&Class::Out("ad hoc, not an m27aot output (no source tree to compare)")]);
    assert_eq!(e3.len(), 7);
}

#[test]
fn inconsistent_builds_are_errors() {
    let Sample { t, o, aot: good, .. } = sample();
    let o = Some(o.0.as_path());
    // an m27aot output that is nowhere in the tree: reported, not an error
    let (gone, _) = macho(0x14, Some(ADHOC));
    let (_p1, aot) = payload(&[("usr/libexec/airportd", &macho(0x11, Some(ADHOC)).0), ("usr/libexec/gone", &gone)]);
    let (_, rows) = tc::build(t.0.as_path(), &aot, o, 2).unwrap();
    assert_eq!(class_of(&rows, "(payload) out1.x86"), [&Class::Out("m27aot output not found in the tree")]);
    // a path the payload installs an m27aot output at holds another Mach-O (here Apple's securityd)
    let (_p2, aot) = payload(&[("usr/sbin/securityd", &gone)]);
    let e = tc::build(t.0.as_path(), &aot, o, 2).unwrap_err().to_string();
    assert!(e.contains("do not verify as ours"), "{e}");
    // an m27aot output changed after the payload was made: not the payload's cdhash any more
    let (mut changed, _) = macho(0x11, Some(ADHOC));
    changed[0x1000] ^= 0xff;
    t.put("usr/libexec/airportd", &changed);
    let e = tc::build(t.0.as_path(), &good, o, 2).unwrap_err().to_string();
    assert!(e.contains("do not verify as ours"), "{e}");
    // dyld present but not Apple's unchanged binary
    t.put("usr/libexec/airportd", &macho(0x11, Some(ADHOC)).0);
    t.put("usr/lib/dyld", &macho(0x22, Some(ADHOC)).0);
    let e = tc::build(t.0.as_path(), &good, o, 2).unwrap_err().to_string();
    assert!(e.contains("dyld"), "{e}");
    // a payload output that is not an intact ad-hoc signature is refused when the payload is read
    let p = Tree::new("badpayload");
    p.put("a.x86", &macho(0x22, Some(APPLE)).0);
    p.put("list.tsv", b"usr/x\ta.x86\n");
    assert!(tc::read_aot(&p.0.join("list.tsv")).is_err());
}

#[test]
fn aot_list_paths_are_checked() {
    assert_eq!(tc::read_aot_list("usr/libexec/airportd\tusr_libexec_airportd.x86\n\n").unwrap(), set(&["usr/libexec/airportd"]));
    for bad in ["/usr/x\tf", "usr/../x\tf", "usr//x\tf", "no-tab"] {
        assert!(tc::read_aot_list(bad).is_err(), "{bad}");
    }
}

/// The list is the same from the folder, from the tree the APFS writer is given (the installer has no folder) and from
/// the volume itself (the install guest unpacks inside a machine).
#[test]
fn the_list_is_the_same_from_every_kind_of_install() {
    use anathema_media::{apfs, apfs_tree, apfs_tree_write as w};
    let Sample { t, o, aot, .. } = sample();
    let uuid = [7u8; 16];
    let (want, rows) = tc::build(t.0.as_path(), &aot, Some(o.0.as_path()), 2).unwrap();
    let want = tc::encode(&uuid, &want).unwrap();
    let mut tree = apfs_tree::load(&t.0, &Default::default()).unwrap().0;
    let (got, tree_rows) = tc::build(&tc::ImageTree::new(&tree).unwrap(), &aot, Some(o.0.as_path()), 3).unwrap();
    assert_eq!(tc::encode(&uuid, &got).unwrap(), want);
    assert_eq!(tc::report(&tree_rows), tc::report(&rows));

    let dir = Tree::new("written");
    // on the volume the files that may be are compressed
    anathema_media::compress::compress(&mut tree, &dir.0.join("spill"), 2).unwrap();
    let img = dir.0.join("v.img");
    let opts = w::Opts { size: Some(1 << 30), vol_uuid: uuid, nx_uuid: [2; 16], volname: "M27".into(), case_sensitive: false, role: 0, preboot: Some([3; 16]), gpt: false, time: None };
    w::write(&tree, &img, &opts).unwrap();
    let (got, vol_rows) = tc::build(&tc::Written(|| apfs::open_image(&img)), &aot, Some(o.0.as_path()), 2).unwrap();
    assert_eq!(tc::encode(&uuid, &got).unwrap(), want);
    assert_eq!(tc::report(&vol_rows), tc::report(&rows));
}

/// A prebuilt AnathemaAMFI takes a list only when it is a good one and fits, and is left as it was otherwise.
#[test]
fn a_list_goes_into_a_prebuilt_kext() {
    let e = tc::Entry { cdhash: [5; 20], hash_type: 2, flags: 1 };
    let list = tc::encode(&[1; 16], &[e]).unwrap();
    let kext = |cap: usize| [&[9u8; 33][..], b"AnathemaTCSlot1\0", &(cap as u32).to_le_bytes(), &[0; 4], &vec![0; cap], b"after"].concat();
    let mut k = kext(200);
    assert!(tc::embedded(&k).is_err(), "a place without a list");
    tc::embed(&mut k, &list).unwrap();
    assert_eq!(tc::embedded(&k).unwrap().as_deref(), Some(&list[..]));
    let mut torn = k.clone();
    let at = torn.windows(4).rposition(|w| w == b"ANTC").unwrap() + 40;
    torn[at] ^= 1;
    assert!(tc::embedded(&torn).is_err(), "a damaged list");
    assert_eq!(tc::embedded(b"an older collection").unwrap(), None);
    assert_eq!(k[33 + 20..33 + 24], (list.len() as u32).to_le_bytes());
    assert_eq!(k[33 + 24..][..list.len()], list[..]);
    assert!(k.ends_with(b"after") && k.len() == kext(200).len());
    // a second install into the same file replaces the list
    let shorter = tc::encode(&[2; 16], &[]).unwrap();
    tc::embed(&mut k, &shorter).unwrap();
    let mut fresh = kext(200);
    tc::embed(&mut fresh, &shorter).unwrap();
    assert!(k == fresh);
    let mut bad = list.clone();
    bad[40] ^= 1;
    for (mut k, l, why) in [
        (kext(list.len() - 1), &list, "room for"),
        (kext(200), &bad, "checksum"),
        (vec![0; 500], &list, "no room"),
        ([kext(200), kext(200)].concat(), &list, "more than one"),
        (kext(200)[..150].to_vec(), &list, "cut short"),
    ] {
        let before = k.clone();
        let err = format!("{:#}", tc::embed(&mut k, l).unwrap_err());
        assert!(err.contains(why), "{err}");
        assert!(k == before, "changed: {why}");
    }
}

fn cc() -> Option<String> {
    let c = std::env::var("CC").unwrap_or_else(|_| "cc".into());
    std::process::Command::new(&c).arg("--version").output().ok().filter(|o| o.status.success()).map(|_| c)
}

/// The file the pipeline writes is the file the kext accepts, and call 95 answers 1 for listed cdhashes only.
#[test]
fn the_kext_reader_accepts_our_file() {
    let Some(cc) = cc() else {
        eprintln!("no C compiler, skipping the kext reader check");
        return;
    };
    let Sample { t, o, aot, want, not, .. } = sample();
    let (entries, _) = tc::build(t.0.as_path(), &aot, Some(o.0.as_path()), 2).unwrap();
    let file = tc::encode(&tc::parse_uuid("01234567-89AB-CDEF-0123-456789ABCDEF").unwrap(), &entries).unwrap();
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("anx-tc-kext-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let k = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/m27/kext/AnathemaAMFI");
    let bin = dir.join("trustcache_test");
    let st = std::process::Command::new(&cc)
        .args(["-std=c11", "-O1", "-Wall", "-Werror", "-o"])
        .arg(&bin)
        .arg(k.join("tests/trustcache_test.c"))
        .arg(k.join("trustcache.c"))
        .status()
        .unwrap();
    assert!(st.success());
    let f = dir.join("tc.bin");
    std::fs::write(&f, &file).unwrap();
    let mut args: Vec<String> = want.iter().map(|(_, h)| anathema_media::hash::hex(h)).collect();
    args.extend(not.iter().map(|(_, h)| format!("!{}", anathema_media::hash::hex(h))));
    let out = std::process::Command::new(&bin).arg(&f).args(&args).output().unwrap();
    let so = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{so}{}", String::from_utf8_lossy(&out.stderr));
    assert!(so.contains("ok, 10 entries, uuid 0123456789abcdef0123456789abcdef"), "{so}");
    // and a flipped byte is refused (fail closed)
    let mut bad = file.clone();
    bad[40] ^= 1;
    std::fs::write(&f, &bad).unwrap();
    let out = std::process::Command::new(&bin).arg(&f).output().unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stdout).contains("checksum does not match"));
    let _ = std::fs::remove_dir_all(&dir);
}
