//! A second copy of a store's blocks on a bare stretch of a drive, for a store that is gone after a restart (the
//! installer's build area is encrypted with a key that only lives in memory; this copy holds nothing but Apple's public
//! files).
//!
//! The stretch is cut into slots of one block each, filled from the front. Nothing on it says which block is where, or
//! how many there are: a slot counts when its SHA-256 is in the chunk list that was just fetched from Apple, and is empty
//! otherwise. So whatever a cut, a damaged drive or somebody else's hands left there, the worst it can do is not to match.
//! There is no file system to mount and no name to follow.
//!
//! Which block is in which slot is written down in the store itself (`copies`), for a fetch that is started again while the
//! store is still there: then nothing is looked at twice.

use super::{State, Store};
use anyhow::{ensure, Context, Result};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fs::File;
use std::io::Write;
use std::os::unix::fs::FileExt;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Mutex;

/// Slots looked at behind the last one that is expected to be filled: the count is a few seconds old.
const MORE: usize = 64;
const READERS: usize = 4;

pub(super) struct Copies {
    dev: File,
    slot: u64,
    slots: Mutex<Slots>,
    /// `copies` in the store: "block slot" lines
    list: File,
    /// a write failed: the drive or its room is at its end, and the download goes on without a second copy
    broken: AtomicBool,
}

struct Slots {
    /// which slot has a block
    of: HashMap<usize, usize>,
    /// slots without one, the first to be used last
    free: Vec<usize>,
}

/// What [`Store::keep_copies`] found.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Found {
    /// blocks, and their bytes, that were right
    pub blocks: usize,
    pub bytes: u64,
    /// slots that should have held a block and did not match any
    pub wrong: usize,
}

impl Store {
    /// Keeps a copy of every block from now on in `path` (a block device, or a file of the size to use), and first takes
    /// from it what is right: about `expected` bytes are looked at (0: nothing is there yet). `progress` gets the bytes
    /// looked at and how many there are.
    pub fn keep_copies(&self, path: &Path, expected: u64, progress: &(dyn Fn(u64, u64) + Sync)) -> Result<Found> {
        use std::io::Seek;
        use std::os::unix::fs::OpenOptionsExt;
        let hashes = self.hashes.as_ref().context("blocks without a chunk list cannot be told from others")?;
        // Apple's blocks have one size but for the last; that one is not kept, it is a download of seconds
        let slot = (0..hashes.len()).map(|i| self.block_span(i).1).max().unwrap_or(0);
        let mut dev = std::fs::OpenOptions::new().read(true).write(true).custom_flags(libc::O_NOFOLLOW).open(path).with_context(|| format!("opening {}", path.display()))?;
        let count = (dev.seek(std::io::SeekFrom::End(0))? / slot) as usize;
        ensure!(count > 0, "{} has no room for a block", path.display());
        // whole blocks: the file's short last one is counted in `expected` and has no slot
        let filled = ((expected / slot) as usize).min(count);
        let list = self.dir.join("copies");
        let known = std::fs::read_to_string(&list).ok().map(|t| known_copies(&t, hashes.len(), count));
        let look = if expected == 0 || known.is_some() { 0 } else { (filled + MORE).min(count) };
        let by_hash: HashMap<&[u8; 32], usize> = hashes.iter().enumerate().filter(|(i, _)| self.block_span(*i).1 == slot).map(|(i, h)| (h, i)).collect();

        let of: Mutex<HashMap<usize, usize>> = Mutex::default();
        let (next, seen, wrong) = (AtomicUsize::new(0), AtomicUsize::new(0), AtomicUsize::new(0));
        let failed: Mutex<Option<anyhow::Error>> = Mutex::new(None);
        std::thread::scope(|s| {
            for _ in 0..READERS.min(look) {
                s.spawn(|| {
                    let mut data = vec![0u8; slot as usize];
                    loop {
                        let at = next.fetch_add(1, Ordering::Relaxed);
                        if at >= look || failed.lock().unwrap().is_some() {
                            return;
                        }
                        // a slot that cannot be read is one that does not match
                        let block = dev.read_exact_at(&mut data, at as u64 * slot).ok().and_then(|_| by_hash.get(&<[u8; 32]>::from(Sha256::digest(&data))).copied());
                        match block {
                            Some(i) => {
                                let first = of.lock().unwrap().insert(i, at).is_none();
                                if !first && at < filled {
                                    wrong.fetch_add(1, Ordering::Relaxed); // the same one twice: no use for the second
                                }
                                if first && self.claim(i) {
                                    let r = self.keep(i, i + 1, &data);
                                    self.finish(i, i + 1, r.is_ok());
                                    if let Err(e) = r {
                                        failed.lock().unwrap().get_or_insert(e);
                                    }
                                }
                            }
                            None if at < filled => {
                                wrong.fetch_add(1, Ordering::Relaxed);
                            }
                            None => {}
                        }
                        let n = seen.fetch_add(1, Ordering::Relaxed) + 1;
                        progress(n as u64 * slot, look as u64 * slot);
                    }
                });
            }
        });
        // the store itself could not be written: the download would fail the same way, and says so
        if let Some(e) = failed.into_inner().unwrap() {
            return Err(e);
        }
        let of = known.unwrap_or(of.into_inner().unwrap());
        let lines: String = of.iter().map(|(b, s)| format!("{b} {s}\n")).collect();
        std::fs::write(&list, lines)?;
        let list = std::fs::OpenOptions::new().append(true).open(&list)?;
        let used: std::collections::HashSet<usize> = of.values().copied().collect();
        let free = (0..count).rev().filter(|s| !used.contains(s)).collect();
        let found = Found { blocks: of.len(), bytes: of.len() as u64 * slot, wrong: wrong.into_inner() };
        let _ = self.copies.set(Copies { dev, slot, slots: Mutex::new(Slots { of, free }), list, broken: AtomicBool::new(false) });
        Ok(found)
    }

    /// Marks a missing block as being worked on; false when it is there, or somebody is at it.
    fn claim(&self, i: usize) -> bool {
        let mut st = self.state.lock().unwrap();
        let missing = st[i] == State::Missing;
        if missing {
            st[i] = State::Fetching;
        }
        missing
    }

    /// Puts blocks `a..b`, already checked, into free slots. Never an error: the store has them.
    pub(super) fn copy_blocks(&self, a: usize, b: usize, data: &[u8]) {
        let Some(c) = self.copies.get() else { return };
        let off = self.bounds[a];
        for i in a..b {
            let (at, len) = self.block_span(i);
            if len != c.slot || c.broken.load(Ordering::Relaxed) {
                continue;
            }
            let slot = {
                let mut s = c.slots.lock().unwrap();
                if s.of.contains_key(&i) {
                    continue;
                }
                let Some(slot) = s.free.pop() else { continue };
                s.of.insert(i, slot);
                slot
            };
            let bytes = &data[(at - off) as usize..(at - off + len) as usize];
            let line = format!("{i} {slot}\n");
            if let Err(e) = c.dev.write_all_at(bytes, slot as u64 * c.slot).and_then(|_| c.dev.sync_data()).and_then(|_| (&c.list).write_all(line.as_bytes())) {
                if !c.broken.swap(true, Ordering::Relaxed) {
                    eprintln!("the download is not kept for after a restart any more: {e}");
                }
            }
        }
    }
}

/// The lines of `copies` that are whole.
fn known_copies(text: &str, blocks: usize, slots: usize) -> HashMap<usize, usize> {
    let whole = &text[..text.rfind('\n').map_or(0, |n| n + 1)];
    whole.lines().filter_map(|l| l.split_once(' ')).filter_map(|(b, s)| Some((b.parse().ok()?, s.parse().ok()?))).filter(|(b, s)| *b < blocks && *s < slots).collect()
}

#[cfg(test)]
mod tests {
    use super::super::tests::{list, sample, serve, tmp};
    use super::*;
    use std::path::PathBuf;
    use std::sync::atomic::AtomicU64;
    use std::sync::Arc;

    const BLOCK: usize = 1000;
    const BLOCKS: usize = 100;

    /// A server, and the bare stretch: room for `slots` blocks, with somebody's old data on it.
    struct Bench {
        data: Arc<Vec<u8>>,
        url: String,
        dir: PathBuf,
        area: PathBuf,
    }
    impl Bench {
        fn new(name: &str, slots: usize) -> Bench {
            Bench::of(name, slots, BLOCKS * BLOCK)
        }
        fn of(name: &str, slots: usize, len: usize) -> Bench {
            let data = Arc::new(sample(len));
            let (url, _) = serve(data.clone(), Arc::new(AtomicU64::new(u64::MAX)), false);
            let dir = tmp(name);
            std::fs::create_dir_all(&dir).unwrap();
            let area = dir.join("area");
            std::fs::write(&area, vec![0x5a; slots * BLOCK + 17]).unwrap();
            Bench { data, url, dir, area }
        }
        /// The store of one start of the installer: always a new one, as the build area is after a restart.
        fn start(&self, expected: u64) -> (Store, Found) {
            let _ = std::fs::remove_dir_all(self.dir.join("store"));
            // one block a request, so that a cut can come at any of them
            let mut s = Store::open(&self.dir.join("store"), &self.url, Some(list(&self.data, BLOCK))).unwrap();
            s.max_run = 1;
            let f = s.keep_copies(&self.area, expected, &|_, _| {}).unwrap();
            (s, f)
        }
        fn fetch(&self, s: &Store) -> Result<()> {
            s.ensure(&[(0, self.data.len() as u64)], 4, &mut |_, _| {})
        }
        /// The same, ended once `cut` blocks were on their way. Says how many are there.
        fn fetch_until(&self, s: &Store, cut: usize) -> usize {
            assert!(s.ensure(&[(0, self.data.len() as u64)], 4, &mut |here, _| if here >= (cut * BLOCK) as u64 { s.stop() }).is_err());
            s.stats().blocks_fetched as usize
        }
        fn change(&self, slot: usize, bytes: &[u8]) {
            std::fs::OpenOptions::new().write(true).open(&self.area).unwrap().write_all_at(bytes, (slot * BLOCK) as u64).unwrap();
        }
    }
    impl Drop for Bench {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    #[test]
    fn a_download_cut_anywhere_goes_on_where_it_was() {
        for cut in [1, 2, 7, 13, 29, 41, 58, 77, 90, 95] {
            let b = Bench::new(&format!("kept-cut-{cut}"), BLOCKS);
            let (s, _) = b.start(0);
            let came = b.fetch_until(&s, cut);
            assert!(came > 0 && came < BLOCKS, "{came}");
            drop(s);
            let (s, f) = b.start((came * BLOCK) as u64);
            assert_eq!((f.blocks, f.wrong), (came, 0), "cut after {cut}");
            b.fetch(&s).unwrap();
            assert_eq!(s.stats().blocks_fetched as usize, BLOCKS - came, "cut after {cut}: only the rest is asked for");
            assert_eq!(std::fs::read(b.dir.join("store/data")).unwrap(), *b.data);
            // and once more, when everything was there and the unpacking was cut
            drop(s);
            let (s, f) = b.start(b.data.len() as u64);
            assert_eq!(f.blocks, BLOCKS);
            b.fetch(&s).unwrap();
            assert_eq!(s.stats().blocks_fetched, 0);
        }
    }

    #[test]
    fn pieces_that_are_not_apples_are_fetched_again_and_their_room_is_used_again() {
        let b = Bench::new("kept-wrong", BLOCKS);
        let (s, _) = b.start(0);
        b.fetch(&s).unwrap();
        drop(s);
        let mut one = vec![0; BLOCK];
        File::open(&b.area).unwrap().read_exact_at(&mut one, 5 * BLOCK as u64).unwrap();
        b.change(3, &[one[0] ^ 1]); // one byte
        b.change(20, &one); // a right piece a second time, over another one
        b.change(50, &vec![0; BLOCK]); // nothing
        b.change(70, b"#!/bin/sh\nrm -rf /\n"); // somebody's
        let (s, f) = b.start(b.data.len() as u64);
        assert_eq!((f.blocks, f.wrong), (BLOCKS - 4, 4));
        b.fetch(&s).unwrap();
        assert_eq!(s.stats().blocks_fetched, 4);
        assert_eq!(std::fs::read(b.dir.join("store/data")).unwrap(), *b.data);
        drop(s);
        assert_eq!(b.start(b.data.len() as u64).1.blocks, BLOCKS, "the four are in the freed slots");
    }

    /// Apple's package ends with a shorter piece, which has no slot: its bytes are in the note, and nothing is wrong.
    #[test]
    fn the_short_last_piece_is_not_called_wrong() {
        let b = Bench::of("kept-short", BLOCKS, BLOCKS * BLOCK - 400);
        let (s, _) = b.start(0);
        b.fetch(&s).unwrap();
        drop(s);
        let (s, f) = b.start(b.data.len() as u64);
        assert_eq!((f.blocks, f.wrong), (BLOCKS - 1, 0));
        b.fetch(&s).unwrap();
        assert_eq!(s.stats().blocks_fetched, 1);
        assert_eq!(std::fs::read(b.dir.join("store/data")).unwrap(), *b.data);
    }

    #[test]
    fn a_stretch_full_of_something_else_only_costs_the_time_to_look() {
        let b = Bench::new("kept-foreign", BLOCKS);
        let (s, f) = b.start(u64::MAX);
        assert_eq!((f.blocks, f.wrong), (0, BLOCKS));
        b.fetch(&s).unwrap();
        assert_eq!(std::fs::read(b.dir.join("store/data")).unwrap(), *b.data);
    }

    #[test]
    fn another_file_of_the_same_size_takes_nothing_over() {
        let b = Bench::new("kept-version", BLOCKS);
        let (s, _) = b.start(0);
        b.fetch(&s).unwrap();
        drop(s);
        let mut new = (*b.data).clone();
        new.iter_mut().for_each(|x| *x ^= 0xff);
        let list_of_new = list(&new, BLOCK);
        let s = Store::open_offline(&b.dir.join("other"), &b.url, new.len() as u64, Some(list_of_new)).unwrap();
        assert_eq!(s.keep_copies(&b.area, new.len() as u64, &|_, _| {}).unwrap().blocks, 0);
    }

    #[test]
    fn a_full_stretch_and_one_that_is_gone_do_not_stop_the_download() {
        let b = Bench::new("kept-full", 10);
        let (s, _) = b.start(0);
        b.fetch(&s).unwrap();
        drop(s);
        let (s, f) = b.start(b.data.len() as u64);
        assert_eq!(f.blocks, 10);
        b.fetch(&s).unwrap();
        assert_eq!(s.stats().blocks_fetched, 90);
        drop(s);
        assert_eq!(std::fs::metadata(&b.area).unwrap().len(), 10 * BLOCK as u64 + 17, "nothing is written behind its end");
        // /dev/full takes no byte, as a drive that has gone
        if Path::new("/dev/full").exists() {
            let s = Store::open_offline(&b.dir.join("again"), &b.url, b.data.len() as u64, Some(list(&b.data, BLOCK))).unwrap();
            let slots = Slots { of: HashMap::new(), free: vec![1, 0] };
            let dev = std::fs::OpenOptions::new().write(true).open("/dev/full").unwrap();
            let list = File::create(b.dir.join("again/copies")).unwrap();
            let _ = s.copies.set(Copies { list, dev, slot: BLOCK as u64, slots: Mutex::new(slots), broken: AtomicBool::new(false) });
            b.fetch(&s).unwrap();
            assert!(s.copies.get().unwrap().broken.load(Ordering::Relaxed));
        }
    }

    /// The connection breaks and the engine is started again, with the store still there.
    #[test]
    fn a_fetch_that_is_started_again_looks_at_nothing_twice() {
        let b = Bench::new("kept-retry", BLOCKS);
        let (s, _) = b.start(0);
        let came = b.fetch_until(&s, 30);
        drop(s);
        let looked = AtomicUsize::new(0);
        let s = Store::open(&b.dir.join("store"), &b.url, Some(list(&b.data, BLOCK))).unwrap();
        let f = s.keep_copies(&b.area, 77 * BLOCK as u64, &|_, _| { looked.fetch_add(1, Ordering::Relaxed); }).unwrap();
        assert_eq!((f.blocks, looked.into_inner()), (came, 0));
        b.fetch(&s).unwrap();
        drop(s);
        assert_eq!(b.start(b.data.len() as u64).1.blocks, BLOCKS, "and the restart after that has all of them");
        // a line cut in the middle is no line
        assert_eq!(known_copies("3 4\n12 3", 100, 100), HashMap::from([(3, 4)]));
        assert_eq!(known_copies("100 1\n1 100\nx\n", 100, 100), HashMap::new());
    }

    #[test]
    fn a_link_in_its_place_is_not_followed() {
        let b = Bench::new("kept-link", BLOCKS);
        let link = b.dir.join("link");
        std::os::unix::fs::symlink(&b.area, &link).unwrap();
        let s = Store::open_offline(&b.dir.join("store"), &b.url, b.data.len() as u64, Some(list(&b.data, BLOCK))).unwrap();
        assert!(s.keep_copies(&link, 1, &|_, _| {}).is_err());
    }
}
