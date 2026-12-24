//! The log an installer up to 0.1.2 left on the boot partition loses its names once, and a cut never costs more than that.
mod common;
use anathema_update::oldlog::{clear_once, FILES, MARK};
use anathema_update::state::Paths;
use common::*;
use fatfs::FatType::{self, Fat16, Fat32};
use std::sync::atomic::Ordering;

const NAMES: [&str; 5] = ["jörg", "Jörg Müller", "Linden House", "00008030-001A2B3C", "192.168.1.42"];

fn old_logs() -> [Vec<u8>; 2] {
    let line = "    131.1 Installer info  core: anathema-core build --user jörg --password-stdin --full-name Jörg Müller --jobs 6\n   12.0 Installer info  wifi: joining \"Linden House\"\n   13.0 Installer info  network: wlan0 is up at 192.168.1.42\n";
    [line.repeat(40).into_bytes(), "[    2.2] usb 1-1: SerialNumber: 00008030-001A2B3C\n".repeat(40).into_bytes()]
}

fn with(kind: FatType, logs: &[(&str, Vec<u8>)]) -> Mem {
    let mut f = standard_files();
    f.extend(logs.iter().map(|(p, d)| (FILES[FILES.iter().position(|x| x == p).unwrap()], d.clone())));
    let refs: Vec<(&str, &[u8])> = f.iter().map(|(p, d)| (*p, d.as_slice())).collect();
    make_fat(kind, if kind == Fat16 { 16 } else { 36 }, &refs)
}

fn old(kind: FatType) -> Mem {
    let [a, b] = old_logs();
    with(kind, &[(FILES[0], a), (FILES[1], b)])
}

/// Anywhere on the partition, also in space no file has.
fn names_in(m: &Mem) -> Vec<&'static str> {
    let d = m.data.lock().unwrap();
    // nearly all of an image is empty
    let used: Vec<u8> = d.chunks(512).filter(|s| *s != [0u8; 512]).flatten().copied().collect();
    NAMES.into_iter().filter(|n| used.windows(n.len()).any(|w| w == n.as_bytes())).collect()
}

fn others(m: &Mem) -> Vec<(String, Vec<u8>)> {
    snapshot(m).into_iter().filter(|(p, _)| !FILES.contains(&p.as_str())).collect()
}

/// Everything but the contents of files is as it was: no entry, no table changed but for the time in the two entries.
fn same_places(a: &Mem, b: &Mem) {
    for f in FILES {
        assert_eq!(snapshot(a)[*f].len(), snapshot(b)[*f].len(), "{f}");
    }
    assert_eq!(others(a), others(b));
}

fn run(env: &Env, m: &Mem) -> usize {
    let op = Opener::new(m.clone());
    clear_once(&Paths::new(env.root()), &op);
    op.writes.load(Ordering::SeqCst)
}

fn done(env: &Env) -> bool {
    Paths::new(env.root()).install_log_cleared().exists()
}

#[test]
fn the_names_are_gone_from_the_whole_partition_and_only_once() {
    for kind in [Fat16, Fat32] {
        let (env, m) = (Env::new(), old(kind));
        let before = m.deep_clone();
        assert_eq!(names_in(&m).len(), NAMES.len());
        assert!(run(&env, &m) > 0 && done(&env));
        assert_eq!(names_in(&m), Vec::<&str>::new());
        same_places(&before, &m);
        for f in FILES {
            let t = String::from_utf8(snapshot(&m)[*f].clone()).unwrap();
            assert!(t.starts_with(MARK) && t[t.find('\n').unwrap()..].bytes().all(|b| b == b'\n'), "{f}");
        }
        // a log that comes later is nobody's business any more
        let later = old(kind);
        assert_eq!(run(&env, &later), 0);
        assert_eq!(names_in(&later).len(), NAMES.len());
        let log = std::fs::read_to_string(Paths::new(env.root()).log()).unwrap();
        assert!(log.contains("emptied (2 files)") && !NAMES.iter().any(|n| log.contains(n)), "{log}");
    }
}

#[test]
fn a_log_without_names_or_none_at_all_is_left_alone() {
    let new = format!("{MARK}account names, network names, serial numbers and addresses are left out of this log.\n  1.0 Installer info  hello\n").into_bytes();
    for m in [with(Fat32, &[(FILES[0], new.clone()), (FILES[1], new)]), standard_image(), with(Fat32, &[(FILES[0], vec![])])] {
        let (env, before) = (Env::new(), m.deep_clone());
        assert_eq!(run(&env, &m), 0);
        assert!(done(&env));
        assert!(*before.data.lock().unwrap() == *m.data.lock().unwrap());
    }
}

#[test]
fn one_shorter_than_the_mark_is_emptied_too() {
    let (env, m) = (Env::new(), with(Fat32, &[(FILES[1], b"00008030-001A2B3C".to_vec())]));
    run(&env, &m);
    assert!(done(&env) && names_in(&m).is_empty());
    let env = Env::new();
    assert_eq!(run(&env, &m), 0, "it is empty already");
}

/// After a cut or a write that failed, whatever part of the writes the drive had kept: the other files are whole, and the
/// next start finishes it. The mark is never on a log that still has a name.
#[test]
fn a_cut_at_any_write_is_made_good_at_the_next_start() {
    for kind in [Fat16, Fat32] {
        let start = old(kind);
        let op = Opener::new(start.deep_clone());
        clear_once(&Paths::new(Env::new().root()), &op);
        let log = op.log.lock().unwrap();
        let (kept, mut open, mut seen) = (start.deep_clone(), Vec::<&Write1>::new(), 0);
        let put = |m: &Mem, w: &Write1| m.data.lock().unwrap()[w.at as usize..][..w.data.len()].copy_from_slice(&w.data);
        for w in log.iter() {
            let Some(w) = w else {
                open.drain(..).for_each(|w| put(&kept, w));
                continue;
            };
            open.push(w);
            for only in [false, true] {
                let m = kept.deep_clone();
                open.iter().filter(|x| !only || std::ptr::eq(**x, w)).for_each(|x| put(&m, x));
                same_places(&start, &m);
                for f in FILES {
                    let t = String::from_utf8_lossy(&snapshot(&m)[*f]).into_owned();
                    assert!(!t.starts_with(MARK) || !NAMES.iter().any(|n| t.contains(n)));
                }
                let env = Env::new();
                run(&env, &m);
                assert!(done(&env) && names_in(&m).is_empty());
                same_places(&start, &m);
                seen += 1;
            }
        }
        assert!(seen > 10, "{seen}");
    }
}

#[test]
fn a_drive_that_fails_or_a_damaged_partition_is_tried_again_and_nothing_else_is_written_to() {
    let m = old(Fat32);
    let env = Env::new();
    let mut op = Opener::new(m.deep_clone());
    op.fail_from = Some(1);
    clear_once(&Paths::new(env.root()), &op);
    assert!(!done(&env));
    let log = std::fs::read_to_string(Paths::new(env.root()).log()).unwrap();
    assert!(log.contains("not emptied"), "{log}");
    // the log's space is the kernel's as well
    let m = with(Fat32, &[(FILES[0], [b"names".to_vec(), vec![0u8; 900]].concat())]);
    let before = m.deep_clone();
    assert_eq!(run(&env, &m), 0);
    assert!(!done(&env) && *before.data.lock().unwrap() == *m.data.lock().unwrap());
}
