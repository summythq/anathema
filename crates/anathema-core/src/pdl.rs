//! Parallel, verified download of one big file whose chunks have known SHA-256 sums (Apple's integrity data).
//!
//! Workers fetch byte ranges over several connections, check every chunk as it arrives and write it at its own
//! offset; a hasher thread feeds the whole-file SHA-256 in file order while the download runs, so nothing has to
//! read the file again afterwards. A state file next to the part file lists verified chunks for resuming.

use anyhow::{bail, Context, Result};
use sha2::{Digest, Sha256};
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Condvar, Mutex};
use std::time::Duration;

/// Biggest run of chunks asked for in one request.
pub const JOB_BYTES: u64 = 32 << 20;

/// Times a request is repeated after its chunks came back wrong.
const BAD_RETRIES: u32 = 3;

/// Connections used unless `ANATHEMA_DL_CONNS` (1 to 16) says otherwise.
pub fn connections() -> usize {
    std::env::var("ANATHEMA_DL_CONNS").ok().and_then(|v| v.trim().parse().ok()).filter(|n| (1..=16).contains(n)).unwrap_or(4)
}

pub struct Plan<'a> {
    pub size: u64,
    /// (length, SHA-256) per chunk, in file order.
    pub list: &'a [(u32, [u8; 32])],
    pub part: &'a Path,
    /// `<part>.chunks`: the etag, then one verified chunk index per line.
    pub state: &'a Path,
    /// Where the part file is renamed to once everything is verified.
    pub target: &'a Path,
    pub etag: &'a str,
    pub conns: usize,
    pub job_bytes: u64,
}

#[cfg(unix)]
fn write_at(f: &File, buf: &[u8], at: u64) -> std::io::Result<()> {
    std::os::unix::fs::FileExt::write_all_at(f, buf, at)
}

#[cfg(unix)]
fn read_at(f: &File, buf: &mut [u8], at: u64) -> std::io::Result<()> {
    std::os::unix::fs::FileExt::read_exact_at(f, buf, at)
}

#[cfg(windows)]
fn write_at(f: &File, mut buf: &[u8], mut at: u64) -> std::io::Result<()> {
    while !buf.is_empty() {
        let n = std::os::windows::fs::FileExt::seek_write(f, buf, at)?;
        if n == 0 {
            return Err(std::io::ErrorKind::WriteZero.into());
        }
        buf = &buf[n..];
        at += n as u64;
    }
    Ok(())
}

#[cfg(windows)]
fn read_at(f: &File, mut buf: &mut [u8], mut at: u64) -> std::io::Result<()> {
    while !buf.is_empty() {
        let n = std::os::windows::fs::FileExt::seek_read(f, buf, at)?;
        if n == 0 {
            return Err(std::io::ErrorKind::UnexpectedEof.into());
        }
        let rest = buf;
        buf = &mut rest[n..];
        at += n as u64;
    }
    Ok(())
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// A run of consecutive chunks fetched with one request.
struct Job {
    first: usize,
    last: usize,
    start: u64,
    end: u64,
}

/// Runs of consecutive chunks that are not done yet, each up to `job_bytes` (a bigger single chunk is its own job).
fn plan_jobs(list: &[(u32, [u8; 32])], offsets: &[u64], done: &[bool], job_bytes: u64) -> Vec<Job> {
    let mut jobs: Vec<Job> = Vec::new();
    let mut open = false;
    for i in 0..list.len() {
        if done[i] {
            open = false;
            continue;
        }
        let last = offsets[i] + list[i].0 as u64 - 1;
        match jobs.last_mut() {
            Some(j) if open && last + 1 - j.start <= job_bytes => {
                j.last = i;
                j.end = last;
            }
            _ => jobs.push(Job { first: i, last: i, start: offsets[i], end: last }),
        }
        open = true;
    }
    jobs
}

fn chunk_ok(f: &File, at: u64, len: u32, want: &[u8; 32], buf: &mut Vec<u8>) -> bool {
    buf.resize(len as usize, 0);
    read_at(f, buf, at).is_ok() && Sha256::digest(&buf[..])[..] == want[..]
}

/// Chunks of an earlier, interrupted run that are still good on disk.
fn resumed(plan: &Plan, f: &File, offsets: &[u64]) -> Vec<bool> {
    let mut done = vec![false; plan.list.len()];
    let have = f.metadata().map(|m| m.len()).unwrap_or(0);
    let etag_file = format!("{}.etag", plan.part.display());
    let candidates: Vec<usize> = if let Ok(text) = std::fs::read_to_string(plan.state) {
        let mut lines = text.lines();
        if lines.next() == Some(plan.etag) && have == plan.size {
            lines.filter_map(|l| l.parse::<usize>().ok()).filter(|&i| i < plan.list.len()).collect()
        } else {
            Vec::new()
        }
    } else if std::fs::read_to_string(&etag_file).is_ok_and(|e| e == plan.etag) && have <= plan.size {
        // the old single-stream downloader: everything up to its length is a candidate
        (0..plan.list.len()).filter(|&i| offsets[i] + plan.list[i].0 as u64 <= have).collect()
    } else {
        Vec::new()
    };
    let mut buf = Vec::new();
    for i in candidates {
        done[i] = chunk_ok(f, offsets[i], plan.list[i].0, &plan.list[i].1, &mut buf);
    }
    done
}

struct Shared {
    done: Mutex<Vec<bool>>,
    cv: Condvar,
    failed: AtomicBool,
    err: Mutex<Option<anyhow::Error>>,
    bytes: AtomicU64,
    state: Mutex<File>,
    next: AtomicUsize,
    live: AtomicUsize,
}

impl Shared {
    fn fail(&self, e: anyhow::Error) {
        self.err.lock().unwrap().get_or_insert(e);
        self.failed.store(true, Ordering::SeqCst);
        // take the lock so a waiting hasher cannot miss the wakeup
        drop(self.done.lock().unwrap());
        self.cv.notify_all();
    }
}

/// Downloads `plan.size` bytes with `fetch(first, last_inclusive)` over `plan.conns` threads, verifying every chunk,
/// and returns the whole-file SHA-256 as hex. The part file is synced and renamed to `plan.target` on success; on
/// failure it stays, with its state file, so the next call only fetches what is missing. `progress` is called about
/// once a second with the verified bytes so far, from the calling thread.
pub fn download(plan: &Plan, fetch: &(dyn Fn(u64, u64) -> Result<Vec<u8>> + Sync), progress: &mut dyn FnMut(u64)) -> Result<String> {
    let total: u64 = plan.list.iter().map(|c| c.0 as u64).sum();
    anyhow::ensure!(total == plan.size, "the chunk list covers {total} bytes, the file has {}", plan.size);
    let offsets: Vec<u64> = plan
        .list
        .iter()
        .scan(0u64, |at, c| {
            let o = *at;
            *at += c.0 as u64;
            Some(o)
        })
        .collect();
    let file = OpenOptions::new().read(true).write(true).create(true).truncate(false).open(plan.part).with_context(|| format!("opening {}", plan.part.display()))?;
    let done = resumed(plan, &file, &offsets);
    if !done.iter().any(|&d| d) {
        file.set_len(0)?;
    }
    file.set_len(plan.size)?;
    let mut state = File::create(plan.state).with_context(|| format!("creating {}", plan.state.display()))?;
    let mut head = format!("{}\n", plan.etag);
    for (i, _) in done.iter().enumerate().filter(|(_, d)| **d) {
        head.push_str(&format!("{i}\n"));
    }
    state.write_all(head.as_bytes())?;
    let state = OpenOptions::new().append(true).open(plan.state)?;
    let have: u64 = done.iter().enumerate().filter(|(_, d)| **d).map(|(i, _)| plan.list[i].0 as u64).sum();
    let jobs = plan_jobs(plan.list, &offsets, &done, plan.job_bytes);
    let conns = plan.conns.clamp(1, 16).min(jobs.len().max(1));
    let sh = Shared {
        done: Mutex::new(done),
        cv: Condvar::new(),
        failed: AtomicBool::new(false),
        err: Mutex::new(None),
        bytes: AtomicU64::new(have),
        state: Mutex::new(state),
        next: AtomicUsize::new(0),
        live: AtomicUsize::new(conns + 1),
    };
    let digest = std::thread::scope(|s| {
        let (sh, file, jobs, offsets) = (&sh, &file, &jobs, &offsets);
        for _ in 0..conns {
            s.spawn(move || {
                if let Err(e) = worker(plan, sh, file, jobs, offsets, fetch) {
                    sh.fail(e);
                }
                sh.live.fetch_sub(1, Ordering::SeqCst);
            });
        }
        let hasher = s.spawn(move || {
            let r = hasher(plan, sh, file, offsets);
            sh.live.fetch_sub(1, Ordering::SeqCst);
            r
        });
        let mut ticks = 0;
        while sh.live.load(Ordering::SeqCst) > 0 {
            std::thread::sleep(Duration::from_millis(50));
            ticks += 1;
            if ticks % 20 == 0 {
                progress(sh.bytes.load(Ordering::SeqCst).min(plan.size.saturating_sub(1)));
            }
        }
        hasher.join().expect("the hashing thread panicked")
    });
    if let Some(e) = sh.err.into_inner().unwrap() {
        return Err(e);
    }
    let digest = digest.context("the hashing thread stopped early")?;
    file.sync_all()?;
    drop(file);
    std::fs::rename(plan.part, plan.target).with_context(|| format!("renaming {} to {}", plan.part.display(), plan.target.display()))?;
    let _ = std::fs::remove_file(plan.state);
    let _ = std::fs::remove_file(format!("{}.etag", plan.part.display()));
    Ok(hex(&digest))
}

fn worker(plan: &Plan, sh: &Shared, file: &File, jobs: &[Job], offsets: &[u64], fetch: &(dyn Fn(u64, u64) -> Result<Vec<u8>> + Sync)) -> Result<()> {
    loop {
        if sh.failed.load(Ordering::SeqCst) {
            return Ok(());
        }
        let Some(job) = jobs.get(sh.next.fetch_add(1, Ordering::SeqCst)) else { return Ok(()) };
        let mut tries = 0;
        let data = loop {
            let data = fetch(job.start, job.end)?;
            anyhow::ensure!(data.len() as u64 == job.end - job.start + 1, "bytes {}-{} came back as {} bytes", job.start, job.end, data.len());
            let bad = (job.first..=job.last).find(|&i| {
                let at = (offsets[i] - job.start) as usize;
                Sha256::digest(&data[at..at + plan.list[i].0 as usize])[..] != plan.list[i].1[..]
            });
            let Some(bad) = bad else { break data };
            tries += 1;
            if tries > BAD_RETRIES {
                bail!("the data at byte {} (bytes {}-{} of the download) is still wrong after {BAD_RETRIES} more tries", offsets[bad], job.start, job.end);
            }
        };
        write_at(file, &data, job.start).with_context(|| format!("writing {}", plan.part.display()))?;
        let mut lines = String::new();
        for i in job.first..=job.last {
            lines.push_str(&format!("{i}\n"));
        }
        sh.state.lock().unwrap().write_all(lines.as_bytes())?;
        sh.bytes.fetch_add(data.len() as u64, Ordering::SeqCst);
        let mut done = sh.done.lock().unwrap();
        done[job.first..=job.last].fill(true);
        drop(done);
        sh.cv.notify_all();
    }
}

/// Feeds the whole-file hash in file order as chunks become verified and written.
fn hasher(plan: &Plan, sh: &Shared, file: &File, offsets: &[u64]) -> Option<[u8; 32]> {
    let mut h = Sha256::new();
    let mut buf = Vec::new();
    for i in 0..plan.list.len() {
        let mut done = sh.done.lock().unwrap();
        while !done[i] {
            if sh.failed.load(Ordering::SeqCst) {
                return None;
            }
            done = sh.cv.wait(done).unwrap();
        }
        drop(done);
        buf.resize(plan.list[i].0 as usize, 0);
        if let Err(e) = read_at(file, &mut buf, offsets[i]) {
            sh.fail(anyhow::Error::from(e).context(format!("reading back {}", plan.part.display())));
            return None;
        }
        h.update(&buf);
    }
    Some(h.finalize().into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use anathema_media::hash;

    fn source(len: usize) -> Vec<u8> {
        let mut x = 0x9e3779b97f4a7c15u64;
        (0..len)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                (x >> 24) as u8
            })
            .collect()
    }

    fn list_of(data: &[u8], chunk: usize) -> Vec<(u32, [u8; 32])> {
        data.chunks(chunk).map(|c| (c.len() as u32, Sha256::digest(c).into())).collect()
    }

    fn dir(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("anathema-pdl-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn run(d: &Path, src: &[u8], list: &[(u32, [u8; 32])], conns: usize, fetch: &(dyn Fn(u64, u64) -> Result<Vec<u8>> + Sync)) -> Result<String> {
        let part = d.join("f.part");
        let state = d.join("f.part.chunks");
        let target = d.join("f");
        let plan = Plan { size: src.len() as u64, list, part: &part, state: &state, target: &target, etag: "\"tag\"", conns, job_bytes: 1 << 20 };
        download(&plan, fetch, &mut |_| {})
    }

    fn slice(src: &[u8], a: u64, b: u64) -> Vec<u8> {
        src[a as usize..=b as usize].to_vec()
    }

    #[test]
    fn downloads_exactly_with_one_and_four_connections() {
        let src = source(10_000_000);
        let list = list_of(&src, 64 << 10);
        for conns in [1, 4] {
            let d = dir(&format!("ok{conns}"));
            let sha = run(&d, &src, &list, conns, &|a, b| Ok(slice(&src, a, b))).unwrap();
            assert_eq!(sha, hash::sha256(&src));
            assert_eq!(std::fs::read(d.join("f")).unwrap(), src);
            assert!(!d.join("f.part").exists() && !d.join("f.part.chunks").exists());
            let _ = std::fs::remove_dir_all(&d);
        }
    }

    #[test]
    fn a_corrupt_answer_is_fetched_again() {
        let src = source(3_000_000);
        let list = list_of(&src, 1000);
        let d = dir("retry");
        let hit = AtomicBool::new(false);
        let sha = run(&d, &src, &list, 4, &|a, b| {
            let mut v = slice(&src, a, b);
            if a <= 1_500_000 && 1_500_000 <= b && !hit.swap(true, Ordering::SeqCst) {
                v[(1_500_000 - a) as usize] ^= 1;
            }
            Ok(v)
        })
        .unwrap();
        assert!(hit.load(Ordering::SeqCst));
        assert_eq!(sha, hash::sha256(&src));
        assert_eq!(std::fs::read(d.join("f")).unwrap(), src);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn an_always_corrupt_range_fails_naming_the_offset() {
        let src = source(3_000_000);
        let list = list_of(&src, 1000);
        let d = dir("bad");
        let calls = AtomicUsize::new(0);
        let e = run(&d, &src, &list, 2, &|a, b| {
            let mut v = slice(&src, a, b);
            if a <= 2_000_500 && 2_000_500 <= b {
                calls.fetch_add(1, Ordering::SeqCst);
                v[(2_000_500 - a) as usize] ^= 1;
            }
            Ok(v)
        })
        .unwrap_err();
        assert!(format!("{e:#}").contains("byte 2000000"), "{e:#}");
        assert_eq!(calls.load(Ordering::SeqCst), 4);
        assert!(!d.join("f").exists());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn resumes_with_only_the_missing_chunks() {
        let src = source(10_000_000);
        let list = list_of(&src, 64 << 10);
        let d = dir("resume");
        let (ok_calls, first_bytes) = (AtomicUsize::new(0), AtomicU64::new(0));
        let r = run(&d, &src, &list, 1, &|a, b| {
            if ok_calls.fetch_add(1, Ordering::SeqCst) == 3 {
                bail!("offline");
            }
            first_bytes.fetch_add(b - a + 1, Ordering::SeqCst);
            Ok(slice(&src, a, b))
        });
        assert!(r.is_err());
        assert!(d.join("f.part").exists() && d.join("f.part.chunks").exists());
        let done = first_bytes.load(Ordering::SeqCst);
        assert!(done > 0);
        let asked = AtomicU64::new(0);
        let sha = run(&d, &src, &list, 4, &|a, b| {
            asked.fetch_add(b - a + 1, Ordering::SeqCst);
            Ok(slice(&src, a, b))
        })
        .unwrap();
        assert_eq!(asked.load(Ordering::SeqCst), src.len() as u64 - done);
        assert_eq!(sha, hash::sha256(&src));
        assert_eq!(std::fs::read(d.join("f")).unwrap(), src);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_different_etag_starts_over() {
        let src = source(2_000_000);
        let list = list_of(&src, 64 << 10);
        let d = dir("etag");
        std::fs::write(d.join("f.part"), &src).unwrap();
        std::fs::write(d.join("f.part.chunks"), "\"other\"\n0\n1\n").unwrap();
        let asked = AtomicU64::new(0);
        run(&d, &src, &list, 2, &|a, b| {
            asked.fetch_add(b - a + 1, Ordering::SeqCst);
            Ok(slice(&src, a, b))
        })
        .unwrap();
        assert_eq!(asked.load(Ordering::SeqCst), src.len() as u64);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn resumes_an_old_single_stream_part_file() {
        let src = source(10_000_000);
        let list = list_of(&src, 64 << 10);
        let d = dir("old");
        std::fs::write(d.join("f.part"), &src[..3_000_000]).unwrap();
        std::fs::write(d.join("f.part.etag"), "\"tag\"").unwrap();
        let asked = AtomicU64::new(0);
        let sha = run(&d, &src, &list, 1, &|a, b| {
            asked.fetch_add(b - a + 1, Ordering::SeqCst);
            Ok(slice(&src, a, b))
        })
        .unwrap();
        // 45 whole chunks fit in the first 3,000,000 bytes
        assert_eq!(asked.load(Ordering::SeqCst), src.len() as u64 - 45 * (64 << 10));
        assert_eq!(sha, hash::sha256(&src));
        assert_eq!(std::fs::read(d.join("f")).unwrap(), src);
        assert!(!d.join("f.part.etag").exists());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn jobs_split_at_done_chunks_and_big_chunks_stand_alone() {
        let list: Vec<(u32, [u8; 32])> = [10u32, 10, 10, 100, 10].iter().map(|&n| (n, [0; 32])).collect();
        let offsets = [0u64, 10, 20, 30, 130];
        let done = [false, false, true, false, false];
        let jobs = plan_jobs(&list, &offsets, &done, 25);
        let got: Vec<(usize, usize)> = jobs.iter().map(|j| (j.first, j.last)).collect();
        assert_eq!(got, [(0, 1), (3, 3), (4, 4)]);
    }
}
