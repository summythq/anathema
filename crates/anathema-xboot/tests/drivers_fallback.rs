//! The loader's side of the way back from added drivers: which collection starts, in every state of the record.
use anathema_xboot::drivers::{choose, recount, split, Phase, State, Trailer, MARKER, PLAIN, STATE};
use anathema_xboot::update::{Esp, MAX_TRIES};
use std::collections::BTreeMap;

#[derive(Default, Clone)]
struct Mem {
    files: BTreeMap<String, Vec<u8>>,
    read_only: bool,
    /// writes succeed but no bytes arrive: a full partition that creates the file and then fails quietly
    full: bool,
    /// removes succeed, creating fails: full or broken in the other way
    create_fails: bool,
    /// says it wrote, kept the old content
    lies: bool,
    unsure: Option<String>,
}

impl Esp for Mem {
    fn read(&mut self, p: &str) -> Option<Vec<u8>> {
        self.files.get(p).cloned()
    }
    fn exists(&mut self, p: &str) -> Option<bool> {
        (self.unsure.as_deref() != Some(p)).then(|| self.files.contains_key(p))
    }
    fn write(&mut self, p: &str, data: &[u8]) -> bool {
        if self.read_only {
            return false;
        }
        if self.lies {
            return true;
        }
        if self.create_fails {
            self.files.remove(p);
            return false;
        }
        if self.full {
            self.files.insert(p.into(), data[..data.len() / 2].to_vec());
            return false;
        }
        self.files.insert(p.into(), data.to_vec());
        true
    }
    fn remove(&mut self, p: &str) -> bool {
        !self.read_only && self.files.remove(p).is_some()
    }
    fn rename(&mut self, _: &str, _: &str) -> bool {
        unreachable!("the loader never moves a collection")
    }
}

fn ids() -> Vec<String> {
    vec!["net.summyt.anathema.rge".into(), "net.summyt.anathema.ps2".into()]
}

fn installed(phase: Phase, tries: u32) -> Mem {
    let mut m = Mem::default();
    m.files.insert(PLAIN.into(), b"plain".to_vec());
    m.files.insert(STATE.into(), State { phase, tries, ids: ids() }.text().into_bytes());
    m
}

fn state(m: &Mem) -> State {
    State::parse(&m.files[STATE]).unwrap()
}

#[test]
fn three_unconfirmed_starts_then_the_plain_collection_for_good() {
    let mut m = installed(Phase::Trying, 0);
    for n in 1..=MAX_TRIES {
        let c = choose(&mut m, false);
        assert!(c.extra, "{c:?}");
        assert_eq!(c.counted, Some(n));
        // counted before the kernel starts: a panic, a hang or a reset from here on leaves this behind
        assert_eq!(state(&m).tries, n);
    }
    for _ in 0..3 {
        let c = choose(&mut m, false);
        assert!(!c.extra, "{c:?}");
        assert_eq!(c.counted, None);
        assert_eq!(state(&m).phase, Phase::BackedOut);
        assert_eq!(state(&m).ids, ids(), "which drivers were on stays recorded");
    }
}

#[test]
fn a_confirmed_install_keeps_its_drivers_and_is_not_written() {
    let mut m = installed(Phase::Confirmed, 2);
    m.read_only = true;
    let before = m.files.clone();
    for _ in 0..5 {
        assert!(choose(&mut m, false).extra);
    }
    assert_eq!(m.files, before);
}

#[test]
fn a_backed_out_install_stays_plain() {
    let mut m = installed(Phase::BackedOut, 3);
    assert!(!choose(&mut m, false).extra);
    assert_eq!(state(&m).phase, Phase::BackedOut);
}

#[test]
fn no_write_no_drivers() {
    for set in [|m: &mut Mem| m.read_only = true, |m: &mut Mem| m.full = true, |m: &mut Mem| m.create_fails = true, |m: &mut Mem| m.lies = true] {
        let mut m = installed(Phase::Trying, 0);
        set(&mut m);
        let c = choose(&mut m, false);
        assert!(!c.extra, "{c:?}");
        assert_eq!(c.counted, None);
        // and whatever the failed write left behind, the next start is plain or counted, never an uncounted try
        let c = choose(&mut m, false);
        assert!(!c.extra, "{c:?}");
    }
    // the tries are used up and the record cannot be rewritten: still plain
    let mut m = installed(Phase::Trying, 3);
    m.read_only = true;
    let c = choose(&mut m, false);
    assert!(!c.extra && c.why.contains("cannot be written"), "{c:?}");
}

#[test]
fn the_marker_file_and_the_key_win_over_every_state_and_count_nothing() {
    for phase in [Phase::Trying, Phase::Confirmed, Phase::BackedOut] {
        let mut m = installed(phase, 1);
        m.files.insert(MARKER.into(), Vec::new());
        let before = m.files.clone();
        assert!(!choose(&mut m, false).extra, "{phase:?}");
        assert_eq!(m.files, before);
        let mut m = installed(phase, 1);
        let before = m.files.clone();
        assert!(!choose(&mut m, true).extra, "{phase:?}");
        assert_eq!(m.files, before);
    }
    // cannot tell whether the marker is there
    let mut m = installed(Phase::Confirmed, 0);
    m.unsure = Some(MARKER.into());
    assert!(!choose(&mut m, false).extra);
}

#[test]
fn a_missing_or_torn_record_starts_plain() {
    let whole = State { phase: Phase::Confirmed, tries: 1, ids: ids() }.text();
    for cut in 0..whole.len() {
        let mut m = installed(Phase::Confirmed, 1);
        m.files.insert(STATE.into(), whole.as_bytes()[..cut].to_vec());
        assert!(!choose(&mut m, false).extra, "cut at {cut}");
    }
    let mut m = installed(Phase::Confirmed, 1);
    m.files.remove(STATE);
    assert!(!choose(&mut m, false).extra);
    for junk in ["state=new\ntries=0\nend\n", "tries=0\nend\n", "state=trying\nend\n", "state=trying\ntries=x\nend\n"] {
        let mut m = installed(Phase::Trying, 0);
        m.files.insert(STATE.into(), junk.as_bytes().to_vec());
        assert!(!choose(&mut m, false).extra, "{junk:?}");
    }
}

#[test]
fn without_a_plain_collection_there_is_nothing_to_choose() {
    let mut m = installed(Phase::BackedOut, 3);
    m.files.remove(PLAIN);
    assert!(choose(&mut m, false).extra);
}

#[test]
fn a_start_that_stops_to_ask_is_not_counted() {
    let mut m = installed(Phase::Trying, 0);
    assert_eq!(choose(&mut m, false).counted, Some(1));
    let new = recount(&m.files[STATE], 0).unwrap();
    assert_eq!(State::parse(new.as_bytes()).unwrap().tries, 0);
    assert_eq!(State::parse(new.as_bytes()).unwrap().ids, ids());
    assert_eq!(recount(b"state=trying\ntries=1\n", 0), None);
}

#[test]
fn the_trailer_is_found_from_the_end_and_nothing_else_is_one() {
    let t = Trailer { ids: ids(), args: vec!["anacpi_events=1".into()] };
    let mut blob = vec![7u8; 4096];
    assert_eq!(split(&blob), None);
    blob.extend(t.bytes());
    assert_eq!(split(&blob), Some((4096, t.clone())));
    assert_eq!(split(&blob[..blob.len() - 1]), None, "cut short");
    assert_eq!(split(b""), None);
    assert_eq!(split(b"ANXDRV1\n"), None);
    let mut long = vec![0u8; 16];
    long.extend(u32::MAX.to_le_bytes());
    long.extend(b"ANXDRV1\n");
    assert_eq!(split(&long), None);
    let c = choose(&mut installed(Phase::Trying, 0), false);
    assert_eq!(c.line(&t), "starting with the added drivers (net.summyt.anathema.rge, net.summyt.anathema.ps2): unconfirmed start 1 of 3");
}
