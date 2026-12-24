//! Updates that replace system programs. The volume and the boot partition change one after the other, so the power is cut
//! here before every write to either (and between any two sectors of the boot partition), the real loader rules and the
//! helper then start again and again, and at every start each system program on the disk must be on the list.
mod common;
use anathema_update::blockdev::{Aligned, Dev};
use anathema_update::esp::EspOpener;
use anathema_update::trustlist;
use anathema_update::updater::{Outcome, Updater};
use anathema_xboot::trustlist::can_replace;
use anathema_xboot::update::{take_back, undo_damaged, Esp, Outcome as Loader};
use common::image::{start, Image};
use common::*;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering::SeqCst};

const A: &str = "/usr/libexec/sharingd";
const B: &str = "/System/Library/CoreServices/talagentd";
const C: &str = "/usr/libexec/untouched";
/// room for the list in every collection here
const ROOM: usize = 1024;

/// An ad-hoc signed x86_64 Mach-O file, small but whole.
fn program(ident: &str, build: u8, requirement: &str) -> Vec<u8> {
    let be = |v: usize| (v as u32).to_be_bytes();
    let mut code = vec![build; 5000];
    code[..4].copy_from_slice(&[0xcf, 0xfa, 0xed, 0xfe]);
    code[4..8].copy_from_slice(&0x0100_0007u32.to_le_bytes());
    code[16..20].copy_from_slice(&1u32.to_le_bytes());
    code[20..24].copy_from_slice(&16u32.to_le_bytes());
    code[32..36].copy_from_slice(&0x1du32.to_le_bytes());
    code[36..40].copy_from_slice(&16u32.to_le_bytes());
    code[40..44].copy_from_slice(&5000u32.to_le_bytes());
    let mut reqs = [be(0xfade_0c01), be(20 + 8 + requirement.len()), be(1), be(3), be(20)].concat();
    reqs.extend([be(0xfade_0c00), be(8 + requirement.len())].concat());
    reqs.extend(requirement.as_bytes());
    let (id_at, hash_at) = (44, 44 + ident.len() + 1);
    let cd_len = hash_at + 2 * 32;
    let sig_len = 12 + 16 + cd_len + reqs.len();
    code[44..48].copy_from_slice(&(sig_len as u32).to_le_bytes());
    let mut cd = [be(0xfade_0c02), be(cd_len), be(0x20100), be(2), be(hash_at), be(id_at), be(0), be(2), be(5000)].concat();
    cd.extend([32, 2, 0, 12]);
    cd.extend([0; 4]);
    cd.extend(ident.as_bytes());
    cd.push(0);
    for p in code.chunks(4096) {
        cd.extend(Sha256::digest(p));
    }
    let cd_at = 12 + 16;
    let mut sig = [be(0xfade_0cc0), be(sig_len), be(2), be(0), be(cd_at), be(2), be(cd_at + cd_len)].concat();
    sig.extend(cd);
    sig.extend(reqs);
    code.extend(sig);
    code
}

fn cdhash(p: &[u8]) -> [u8; 20] {
    anathema_update::macho::read(&mut io::Cursor::new(p), true).filter(|s| s.verified).unwrap().hashes[0].0
}

fn hex(h: &[u8]) -> String {
    h.iter().map(|b| format!("{b:02x}")).collect()
}

fn a(build: u8) -> Vec<u8> {
    program("com.apple.sharingd", build, "anchor apple a")
}
fn b(build: u8) -> Vec<u8> {
    program("com.apple.talagentd", build, "anchor apple b")
}

/// A collection as the loader reads it: AnathemaAMFI's slot with its size word (trustcache.h), and a list of `hashes`.
fn collection(fill: u8, hashes: &[[u8; 20]]) -> Vec<u8> {
    let mut l = Vec::new();
    if !hashes.is_empty() {
        l.extend(b"ANTC\x01\0\0\0");
        l.extend([5; 16]);
        l.extend((hashes.len() as u32).to_le_bytes());
        l.extend([0; 4]);
        for h in hashes.iter().collect::<BTreeSet<_>>() {
            l.extend(h);
            l.extend([2, 1]);
        }
        let sum = Sha256::digest(&l);
        l.extend(sum);
    }
    let mut i = vec![fill; 3000];
    i.extend((24 + ROOM as u32).to_le_bytes());
    i.extend([0; 12]);
    i.extend(b"AnathemaTCSlot1\0");
    i.extend((ROOM as u32).to_le_bytes());
    i.extend((l.len() as u32).to_le_bytes());
    l.resize(ROOM, 0);
    i.extend(l);
    i.extend(vec![fill; 2000]);
    i
}

fn listed(kc: &[u8]) -> BTreeSet<[u8; 20]> {
    trustlist::read(kc).unwrap().entries.keys().copied().collect()
}

/// The power: goes after `left` more writes, to whichever disk. What runs afterwards writes nothing.
struct Power {
    left: AtomicIsize,
    gone: AtomicBool,
}
impl Power {
    fn new(left: isize) -> Self {
        Power { left: AtomicIsize::new(left), gone: AtomicBool::new(false) }
    }
    fn write(&self) {
        if self.left.fetch_sub(1, SeqCst) <= 0 && !self.gone.swap(true, SeqCst) {
            std::panic::resume_unwind(Box::new("power cut"));
        }
    }
}

struct Disk<'p>(Mem, &'p Power);
struct Raw(Mem, *const Power);
impl Read for Raw {
    fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
        self.0.read(b)
    }
}
impl Seek for Raw {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        self.0.seek(to)
    }
}
impl Write for Raw {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        // SAFETY: the power outlives every device opened in `with`
        let p = unsafe { &*self.1 };
        if !p.gone.load(SeqCst) {
            p.write();
        }
        if p.gone.load(SeqCst) {
            return Err(io::Error::new(io::ErrorKind::Other, "no power"));
        }
        self.0.write(b)
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
impl EspOpener for Disk<'_> {
    fn open(&self) -> Result<Box<dyn Dev>, String> {
        let len = self.0.len();
        Ok(Box::new(Aligned::new(Raw(self.0.clone(), self.1), Some(len)).map_err(|e| e.to_string())?))
    }
}

struct Mac {
    env: Env,
    esp: Mem,
    boots: usize,
}

impl Mac {
    fn new() -> Mac {
        let env = Env::new();
        for (p, d) in [(A, a(0)), (B, b(0)), (C, program("com.apple.c", 0, "anchor apple c"))] {
            put(&env.root(), p, &d);
        }
        let mut files = standard_files();
        files[1].1 = collection(2, &[cdhash(&a(0)), cdhash(&b(0)), cdhash(&program("com.apple.c", 0, "anchor apple c"))]);
        let refs: Vec<(&str, &[u8])> = files.iter().map(|(p, d)| (*p, d.as_slice())).collect();
        Mac { env, esp: make_image(36, &refs), boots: 0 }
    }

    fn copy(&self) -> Mac {
        let env = Env::new();
        let r = std::process::Command::new("cp").arg("-a").arg(format!("{}/.", self.env.dir.path().display())).arg(env.dir.path()).status();
        assert!(r.unwrap().success());
        Mac { env, esp: self.esp.deep_clone(), boots: self.boots }
    }

    /// One run of the helper with this much power. None: it was cut off.
    fn with<T>(&self, power: isize, f: impl FnOnce(&Updater) -> T) -> Option<T> {
        let p = Power::new(power);
        let disk = Disk(self.esp.clone(), &p);
        let step = || p.write();
        let mut u = Updater::new(self.env.root(), key().verifying_key(), &disk);
        u.session = format!("boot-{}", self.boots);
        u.before_write = &step;
        catch_unwind(AssertUnwindSafe(|| f(&u))).ok()
    }

    /// Lays an update out as the app hands it over.
    fn stage(&self, version: &str, fill: u8, programs: &[(&str, Vec<u8>)]) -> String {
        let mut up = vec![UpFile { name: "xkc.bin", target: "esp:anathema/xkc.bin", component: "kexts", data: collection(fill, &[]) }];
        if !programs.is_empty() {
            up.push(UpFile { name: "programs.tar", target: "programs:programs.tar", component: "programs", data: tar_of(programs) });
        }
        let dir = self.env.staged(version);
        write_update(&dir, &manifest_json(version, Some("0.1.0"), &up), &up);
        dir.to_str().unwrap().into()
    }

    fn on_disk(&self, p: &str) -> Vec<u8> {
        std::fs::read(self.env.root().join(&p[1..])).unwrap()
    }

    fn kc(&self) -> Vec<u8> {
        Image(self.esp.clone()).read("anathema/xkc.bin").unwrap()
    }

    /// The loader, then macOS. Every program on the disk is on the list macOS starts with, or this panics. `reaches`:
    /// macOS comes up and runs the helper.
    fn boot(&mut self, reaches: bool) {
        self.boots += 1;
        let (mut esp, mut log) = (Image(self.esp.clone()), String::new());
        for _ in 0..8 {
            if start(&mut esp) == Loader::RolledBack {
                continue;
            }
            if esp.read("anathema/xkc.bin").is_some_and(|k| can_replace(&k)) {
                break;
            }
            match undo_damaged(&mut esp, can_replace, &mut log) {
                Loader::RolledBack => assert!(take_back(&mut esp, &mut log), "{log}"),
                o => assert_ne!(o, Loader::Failed, "{log}"),
            }
        }
        let there: Vec<(String, usize)> = snapshot(&self.esp).into_iter().map(|(n, d)| (n, d.len())).collect();
        let kc = Image(self.esp.clone()).read("anathema/xkc.bin").unwrap_or_default();
        assert!(can_replace(&kc), "boot {}: the loader does not start this list: {log}{there:?}", self.boots);
        let list = listed(&kc);
        for p in [A, B, C] {
            assert!(list.contains(&cdhash(&self.on_disk(p))), "boot {}: {p} is not on the list\n{log}", self.boots);
        }
        // whatever the loader may go back to later has to have them too
        if let Some(prev) = esp.read("anathema/xkc.bin.prev").filter(|k| can_replace(k) && esp.read("anathema/update-undo").is_some() && esp.read("anathema/update-pending").is_none()) {
            let prev = listed(&prev);
            assert!([A, B, C].iter().all(|p| prev.contains(&cdhash(&self.on_disk(p)))), "the earlier collection lacks a program");
        }
        if reaches {
            self.with(isize::MAX, |u| u.process_queue());
        }
    }

    fn no_leftovers(&self) {
        for d in ["usr/libexec", "System/Library/CoreServices"] {
            for e in std::fs::read_dir(self.env.root().join(d)).unwrap() {
                let n = e.unwrap().file_name().into_string().unwrap();
                assert!(!n.starts_with('.'), "{n} left behind");
            }
        }
        assert!(!snapshot(&self.esp).contains_key("anathema/xkc.bin.prev.new"));
        assert!(!self.env.root().join("Library/Anathema/Updates/programs/next.json").exists());
    }

    fn message(&self) -> String {
        self.env.status()["message"].as_str().unwrap().into()
    }
}

fn put(root: &Path, p: &str, d: &[u8]) {
    let at = root.join(&p[1..]);
    std::fs::create_dir_all(at.parent().unwrap()).unwrap();
    std::fs::write(&at, d).unwrap();
    #[cfg(unix)]
    std::fs::set_permissions(&at, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
}

fn tar_of(programs: &[(&str, Vec<u8>)]) -> Vec<u8> {
    let mut t = tar::Builder::new(Vec::new());
    let mut add = |n: &str, d: &[u8]| {
        let mut h = tar::Header::new_gnu();
        h.set_size(d.len() as u64);
        h.set_mode(0o644);
        h.set_cksum();
        t.append_data(&mut h, n, d).unwrap();
    };
    let index: Vec<Value> =
        programs.iter().enumerate().map(|(i, (p, d))| json!({"path": p, "file": format!("p{i}"), "cdhash": hex(&cdhash(d))})).collect();
    add("programs.json", &serde_json::to_vec(&json!({"format": 1, "programs": index})).unwrap());
    for (i, (_, d)) in programs.iter().enumerate() {
        add(&format!("p{i}"), d);
    }
    t.into_inner().unwrap()
}

/// Cuts the power before write 0, 1, 2... of `run` on a copy of `start`, until one run gets through; after each, `then`.
fn every_cut(start: &Mac, run: impl Fn(&Updater), then: impl Fn(Mac, bool)) -> usize {
    for n in 0.. {
        let m = start.copy();
        let done = m.with(n, &run).is_some();
        eprintln!("power cut before write {n}");
        then(m, done);
        if done {
            return n as usize;
        }
    }
    unreachable!()
}

fn hs(v: &[&[u8]]) -> BTreeSet<[u8; 20]> {
    v.iter().map(|p| cdhash(p)).collect()
}
fn c() -> Vec<u8> {
    program("com.apple.c", 0, "anchor apple c")
}

/// 0.2.0 is in and running, with A and B replaced
fn updated() -> Mac {
    let mut m = Mac::new();
    let s = m.stage("0.2.0", 12, &[(A, a(1)), (B, b(1))]);
    assert_eq!(m.with(isize::MAX, |u| u.apply(&s)), Some(Outcome::Done), "{}", m.message());
    m.boot(true);
    m
}

#[test]
fn the_list_goes_first_then_the_programs_and_the_next_update_drops_the_old_ones() {
    let mut m = Mac::new();
    let s = m.stage("0.2.0", 12, &[(A, a(1)), (B, b(1))]);
    assert_eq!(m.with(isize::MAX, |u| u.apply(&s)), Some(Outcome::Done), "{}", m.message());
    let both = hs(&[&a(0), &a(1), &b(0), &b(1), &c()]);
    assert_eq!(listed(&m.kc()), both);
    assert_eq!((m.on_disk(A), m.on_disk(B)), (a(0), b(0)), "no program changes before the new list has started");
    // the helper runs again whenever the app asks something, and the kernel still has the earlier list
    m.with(isize::MAX, |u| u.process_queue());
    assert_eq!((m.on_disk(A), m.on_disk(B)), (a(0), b(0)), "nor before the restart");
    m.boot(true);
    assert_eq!((m.on_disk(A), m.on_disk(B)), (a(1), b(1)));
    assert_eq!(m.message(), "Update 0.2.0 started fine.");
    let esp = snapshot(&m.esp);
    assert_eq!(listed(&esp["anathema/xkc.bin.prev"]), both, "the one to go back to lists the new programs");
    assert_eq!(esp["anathema/xkc.bin.prev"][..3000], vec![2u8; 3000], "and is otherwise the earlier one");
    m.no_leftovers();
    // one more program update: A2 comes, A0 and B0 go
    let s = m.stage("0.3.0", 13, &[(A, a(2))]);
    assert_eq!(m.with(isize::MAX, |u| u.apply(&s)), Some(Outcome::Done), "{}", m.message());
    assert_eq!(listed(&m.kc()), hs(&[&a(1), &a(2), &b(1), &c()]));
    m.boot(true);
    assert_eq!(m.on_disk(A), a(2));
    assert_eq!(listed(&snapshot(&m.esp)["anathema/xkc.bin.prev"]), hs(&[&a(1), &a(2), &b(1), &c()]), "nor in the earlier one");
    // and one of boot files only takes the replaced ones out as well
    let s = m.stage("0.4.0", 14, &[]);
    assert_eq!(m.with(isize::MAX, |u| u.apply(&s)), Some(Outcome::Done), "{}", m.message());
    m.boot(true);
    for k in ["anathema/xkc.bin", "anathema/xkc.bin.prev"] {
        assert_eq!(listed(&snapshot(&m.esp)[k]), hs(&[&a(2), &b(1), &c()]), "{k}");
    }
    m.boot(true);
    m.no_leftovers();
}

#[test]
fn power_cuts_while_installing() {
    let start = Mac::new();
    let s = start.stage("0.2.0", 12, &[(A, a(1)), (B, b(1))]);
    let n = every_cut(&start, |u| { let _ = u.apply(&s); }, |mut m, _| {
        (0..3).for_each(|_| m.boot(true));
        let done = m.on_disk(A) == a(1);
        assert_eq!(m.on_disk(B), b(done as u8), "half of the programs");
        assert_eq!(m.kc()[0], if done { 12 } else { 2 });
        m.no_leftovers();
        // and the same update goes in afterwards
        if !done {
            assert_eq!(m.with(isize::MAX, |u| u.apply(&s)), Some(Outcome::Done), "{}", m.message());
            m.boot(true);
            assert_eq!((m.on_disk(A), m.on_disk(B)), (a(1), b(1)));
        }
    });
    assert!(n > 50, "only {n} writes");
}

#[test]
fn power_cuts_after_the_first_start() {
    let mut start = Mac::new();
    let s = start.stage("0.2.0", 12, &[(A, a(1)), (B, b(1))]);
    start.with(isize::MAX, |u| u.apply(&s));
    start.boot(false);
    let half = std::cell::Cell::new(0);
    let n = every_cut(&start, |u| { let _ = u.process_queue(); }, |mut m, _| {
        half.set(half.get() + (m.on_disk(A) == a(1) && m.on_disk(B) == b(0)) as usize);
        (0..2).for_each(|_| m.boot(true));
        assert_eq!((m.on_disk(A), m.on_disk(B)), (a(1), b(1)));
        assert_eq!(listed(&m.kc()), hs(&[&a(0), &a(1), &b(0), &b(1), &c()]));
        assert_eq!(m.message(), "Update 0.2.0 started fine.");
        m.no_leftovers();
    });
    assert!(n > 20 && half.get() > 0, "{n} writes, {} with half of the programs", half.get());
}

#[test]
fn power_cuts_in_the_second_update_and_its_start() {
    let start = updated();
    let s = start.stage("0.3.0", 13, &[(A, a(2))]);
    let three = |m: &Mac| [0u8, 1, 2].iter().all(|v| listed(&m.kc()).contains(&cdhash(&a(*v))));
    every_cut(&start, |u| { let _ = u.apply(&s); }, |mut m, _| {
        (0..3).for_each(|_| m.boot(true));
        assert!(!three(&m), "a program from two versions ago is still trusted beside the newest");
        m.no_leftovers();
    });
    let mut next = start.copy();
    let s = next.stage("0.3.0", 13, &[(A, a(2))]);
    next.with(isize::MAX, |u| u.apply(&s));
    next.boot(false);
    every_cut(&next, |u| { let _ = u.process_queue(); }, |mut m, _| {
        (0..2).for_each(|_| m.boot(true));
        assert_eq!((m.on_disk(A), m.on_disk(B)), (a(2), b(1)));
        assert_eq!(listed(&m.kc()), hs(&[&a(1), &a(2), &b(1), &c()]));
        m.no_leftovers();
    });
}

#[test]
fn an_update_that_does_not_start_leaves_everything_as_it_was() {
    let mut m = Mac::new();
    let before = snapshot(&m.esp);
    let s = m.stage("0.2.0", 12, &[(A, a(1)), (B, b(1))]);
    m.with(isize::MAX, |u| u.apply(&s));
    (0..3).for_each(|_| m.boot(false));
    m.boot(true);
    assert_eq!((m.on_disk(A), m.on_disk(B)), (a(0), b(0)));
    assert_eq!(snapshot(&m.esp)["anathema/xkc.bin"], before["anathema/xkc.bin"], "the list without the new programs");
    assert!(m.message().contains("did not start, so Anathema went back to 0.1.0"), "{}", m.message());
    m.no_leftovers();
}

#[test]
fn undone_by_the_user_the_programs_go_back_too_whenever_the_power_fails() {
    let start = updated();
    every_cut(&start, |u| { let _ = u.rollback(); }, |mut m, _| {
        (0..2).for_each(|_| m.boot(true));
        assert_eq!(m.with(isize::MAX, |u| u.rollback()).is_some(), true);
        m.boot(true);
        assert_eq!((m.on_disk(A), m.on_disk(B)), (a(0), b(0)));
        assert_eq!((m.kc()[0], m.env.install()["system"].as_str()), (2, Some("0.1.0")));
        m.no_leftovers();
        assert_eq!(listed(&m.kc()), hs(&[&a(0), &b(0), &c()]), "the undone programs are off the list at once");
        let s = m.stage("0.3.0", 13, &[(A, a(2))]);
        assert_eq!(m.with(isize::MAX, |u| u.apply(&s)), Some(Outcome::Done), "{}", m.message());
        assert_eq!(listed(&m.kc()), hs(&[&a(0), &a(2), &b(0), &c()]));
    });
}

/// The second update fails before it changed a file: the first is still in, programs and all, and can still be undone.
#[test]
fn an_update_that_fails_early_leaves_the_last_ones_undo() {
    for n in [0, 1, 5] {
        let mut m = updated();
        let s = m.stage("0.3.0", 13, &[(A, a(2))]);
        let mut op = Opener::new(m.esp.clone());
        op.fail_at = Some(n);
        assert_eq!(Updater::new(m.env.root(), key().verifying_key(), &op).apply(&s), Outcome::Failed);
        assert_eq!(m.message(), "Could not write the update to the boot partition. Nothing was changed.");
        m.no_leftovers();
        m.boot(true);
        assert_eq!((m.on_disk(A), m.on_disk(B), m.env.install()["system"].as_str()), (a(1), b(1), Some("0.2.0")), "write {n}");
        assert_eq!(m.with(isize::MAX, |u| u.rollback()), Some(Outcome::Done), "write {n}: {}", m.message());
        m.boot(true);
        assert_eq!((m.on_disk(A), m.on_disk(B), m.kc()[0]), (a(0), b(0), 2), "write {n}");
    }
}

#[test]
fn damaged_later_the_loader_goes_back_and_the_programs_follow() {
    for harm in ["damaged", "cut", "swapped"] {
        let mut m = updated();
        let mut kc = m.kc();
        let list = 3000 + 16 + 24;
        match harm {
            "damaged" => kc[list + 40] ^= 1,
            "cut" => kc.truncate(list + 90),
            _ => {
                // two entries change places, and the checksum is made to fit
                let (x, y) = (list + 32, list + 54);
                (0..22).for_each(|i| kc.swap(x + i, y + i));
                let end = list + 32 + 5 * 22;
                let sum = Sha256::digest(&kc[list..end]);
                kc[end..end + 32].copy_from_slice(&sum);
            }
        }
        assert!(!can_replace(&kc), "{harm}: the loader refuses this list");
        assert!(Image(m.esp.clone()).write("anathema/xkc.bin", &kc));
        m.boot(true); // the new programs with the earlier collection: listed there too
        assert_eq!((m.kc()[0], m.on_disk(A), m.on_disk(B)), (2, a(0), b(0)), "{harm}");
        m.boot(true);
        m.no_leftovers();
    }
}

/// The loader went back; the power goes again while the helper brings the programs back and takes note of it.
#[test]
fn power_cuts_on_the_way_back_lose_neither_programs_nor_the_message() {
    let mut start = updated();
    let mut kc = start.kc();
    kc[3000 + 16 + 24 + 40] ^= 1;
    assert!(Image(start.esp.clone()).write("anathema/xkc.bin", &kc));
    start.boot(false);
    let n = every_cut(&start, |u| { let _ = u.process_queue(); }, |mut m, _| {
        m.boot(true);
        assert_eq!((m.kc()[0], m.on_disk(A), m.on_disk(B)), (2, a(0), b(0)));
        assert_eq!(m.message(), "The startup files of 0.2.0 were damaged, so Anathema went back to 0.1.0.");
        m.boot(true);
        m.no_leftovers();
    });
    assert!(n > 10, "{n}");
}

#[test]
fn an_older_whole_list_is_not_built_upon() {
    // the loader cannot know that a whole list is an old one, but no update makes it worse
    let mut m = updated();
    let old = snapshot(&Mac::new().esp)["anathema/xkc.bin"].clone();
    assert!(can_replace(&old));
    Image(m.esp.clone()).write("anathema/xkc.bin", &old);
    let s = m.stage("0.3.0", 13, &[(A, a(2))]);
    assert_eq!(m.with(isize::MAX, |u| u.apply(&s)), Some(Outcome::Failed));
    assert!(m.message().contains(A), "{}", m.message());
    m.boots += 1;
    assert_eq!(m.kc(), old);
}

#[test]
fn refused_with_the_programs_name_and_nothing_changed() {
    let cases: Vec<(&str, Box<dyn Fn(&Mac)>, Vec<(&str, Vec<u8>)>, &str)> = vec![
        ("another identifier", Box::new(|_| {}), vec![(A, program("com.apple.other", 1, "anchor apple a"))], A),
        ("another requirement", Box::new(|_| {}), vec![(A, program("com.apple.sharingd", 1, "anchor apple x"))], A),
        ("a copy that would stay", Box::new(|m| put(&m.env.root(), "/usr/libexec/copy", &a(0))), vec![(A, a(1))], "/usr/libexec/copy"),
        ("a second name", Box::new(|m| std::fs::hard_link(m.env.root().join(&A[1..]), m.env.root().join("usr/libexec/link")).unwrap()), vec![(A, a(1))], A),
        ("not listed", Box::new(|m| put(&m.env.root(), A, &a(7))), vec![(A, a(1))], A),
        ("not there", Box::new(|_| {}), vec![("/usr/libexec/newone", a(1))], "/usr/libexec/newone"),
        ("changed pages", Box::new(|_| {}), vec![(A, { let mut p = a(1); p[4500] ^= 1; p })], A),
    ];
    for (why, prepare, programs, named) in cases {
        let m = Mac::new();
        prepare(&m);
        let (before, was) = (snapshot(&m.esp), m.on_disk(A));
        let s = if why == "changed pages" {
            // cdhash() insists on whole pages
            let good = m.stage("0.2.0", 12, &[(A, a(1))]);
            let mut t = std::fs::read(Path::new(&good).join("programs.tar")).unwrap();
            let at = t.windows(5000).position(|w| w == &a(1)[..5000]).unwrap();
            t[at + 4500] ^= 1;
            let up = vec![
                UpFile { name: "xkc.bin", target: "esp:anathema/xkc.bin", component: "kexts", data: collection(12, &[]) },
                UpFile { name: "programs.tar", target: "programs:programs.tar", component: "programs", data: t },
            ];
            write_update(&m.env.staged("0.2.0"), &manifest_json("0.2.0", None, &up), &up);
            good
        } else {
            m.stage("0.2.0", 12, &programs)
        };
        assert_eq!(m.with(isize::MAX, |u| u.apply(&s)), Some(Outcome::Failed), "{why}");
        assert!(m.message().contains(named) && m.message().contains("Nothing was changed"), "{why}: {}", m.message());
        assert_eq!((snapshot(&m.esp), m.on_disk(A)), (before, was), "{why}");
        m.no_leftovers();
    }
}

#[test]
fn a_program_that_cannot_be_put_in_place_takes_the_others_back() {
    let mut m = Mac::new();
    let s = m.stage("0.2.0", 12, &[(A, a(1)), (B, b(1))]);
    m.with(isize::MAX, |u| u.apply(&s));
    // the laid aside copy of B is damaged before the restart
    let laid = m.env.root().join("Library/Anathema/Updates/programs/0.2.0/new/1");
    std::fs::write(laid, b"x").unwrap();
    m.boot(true);
    assert_eq!((m.on_disk(A), m.on_disk(B)), (a(0), b(0)));
    assert!(m.message().contains("the earlier ones stay"), "{}", m.message());
    m.boot(true);
    m.no_leftovers();
}

#[test]
fn the_release_script_checks_the_same_and_its_update_goes_in() {
    if !std::process::Command::new("openssl").arg("version").output().is_ok_and(|o| o.stdout.starts_with(b"OpenSSL 3") || o.stdout.starts_with(b"OpenSSL 4")) {
        eprintln!("skipped: no OpenSSL 3");
        return;
    }
    use ed25519_dalek::pkcs8::{spki::der::pem::LineEnding, EncodePrivateKey};
    let mut m = Mac::new();
    let d = m.env.dir.path().to_path_buf();
    std::fs::write(d.join("key.pem"), key().to_pkcs8_pem(LineEnding::LF).unwrap().as_bytes()).unwrap();
    std::fs::write(d.join("xkc.bin"), collection(12, &[])).unwrap();
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/release/system-update.sh");
    let run = |new: &str, out: &str| {
        std::process::Command::new("bash").arg(&script).env("PACK_PROGRAMS", env!("CARGO_BIN_EXE_pack-programs"))
            .arg("--programs").arg(d.join(new)).arg(m.env.root()).arg("0.3.0").arg(d.join(out)).arg(d.join("key.pem"))
            .arg(format!("{}=esp:anathema/xkc.bin:kexts", d.join("xkc.bin").display())).output().unwrap()
    };
    put(&d.join("other"), A, &program("com.apple.sharingd", 1, "anchor apple x"));
    let o = run("other", "o1");
    assert!(!o.status.success() && String::from_utf8_lossy(&o.stderr).contains(A), "{o:?}");
    assert!(!d.join("o1/manifest.json.sig").exists(), "nothing is signed");
    put(&d.join("new"), A, &a(1));
    put(&m.env.root(), "/usr/libexec/copy", &a(0));
    let o = run("new", "o2");
    assert!(!o.status.success() && String::from_utf8_lossy(&o.stderr).contains("/usr/libexec/copy"), "{o:?}");
    std::fs::remove_file(m.env.root().join("usr/libexec/copy")).unwrap();
    let o = run("new", "o3");
    assert!(o.status.success(), "{o:?}");
    let s = d.join("o3");
    write_revoked(&s, &revoked_json(1, &[], &[]));
    m.env.write_install(&json!({"system": "0.2.0", "components": {}, "previous": null}));
    assert_eq!(m.with(isize::MAX, |u| u.apply(s.to_str().unwrap())), Some(Outcome::Done), "{}", m.message());
    m.boot(true);
    assert_eq!(m.on_disk(A), a(1));
}
