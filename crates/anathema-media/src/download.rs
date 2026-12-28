use crate::hash;
use crate::http;
use anyhow::{bail, Context, Result};
use reqwest::{header, StatusCode};
use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

pub fn default_out() -> PathBuf {
    if cfg!(windows) {
        PathBuf::from("D:\\anathema-media")
    } else {
        PathBuf::from("/mnt/d/anathema-media")
    }
}

pub fn on_root_fs(path: &Path) -> bool {
    #[cfg(unix)]
    {
        let Ok(mounts) = std::fs::read_to_string("/proc/mounts") else { return false };
        let probe = {
            let mut p = path.to_path_buf();
            while !p.exists() {
                if !p.pop() {
                    break;
                }
            }
            p.canonicalize().unwrap_or(p)
        };
        let mut best: Option<(usize, bool)> = None;
        for line in mounts.lines() {
            let mut f = line.split_whitespace();
            let (Some(_dev), Some(mp), Some(fs)) = (f.next(), f.next(), f.next()) else { continue };
            if probe.starts_with(mp) {
                let native = matches!(fs, "ext4" | "overlay" | "btrfs" | "xfs");
                if best.is_none_or(|(l, _)| mp.len() >= l) {
                    best = Some((mp.len(), native));
                }
            }
        }
        best.is_some_and(|(_, native)| native)
    }
    #[cfg(not(unix))]
    {
        let s = path.to_string_lossy().to_ascii_lowercase();
        s.starts_with("c:")
    }
}

pub fn guard_out(out: &Path, explicit: bool) -> Result<()> {
    if !explicit && on_root_fs(out) {
        bail!(
            "{} is not on the data drive (is D: mounted?); pass --out to override",
            out.display()
        );
    }
    Ok(())
}

pub fn verify_sha1(path: &Path, expected: &str) -> Result<bool> {
    let f = File::open(path)?;
    let total = f.metadata()?.len();
    let mut last = Instant::now();
    let got = hash::sha1_reader(f, &mut |n| {
        if last.elapsed() > Duration::from_secs(2) {
            eprint!("\rverifying {:5.1}%", n as f64 * 100.0 / total as f64);
            last = Instant::now();
        }
    })?;
    eprintln!("\rverified sha1 {got}");
    Ok(got.eq_ignore_ascii_case(expected))
}

pub fn download(url: &str, dir: &Path, sha1: Option<&str>) -> Result<PathBuf> {
    std::fs::create_dir_all(dir)?;
    let name = url.rsplit('/').next().context("bad url")?;
    let target = dir.join(name);
    let part = dir.join(format!("{name}.part"));
    let meta = dir.join(format!("{name}.part.etag"));
    if target.exists() {
        match sha1 {
            Some(h) if !verify_sha1(&target, h)? => bail!("{} exists but fails sha1", target.display()),
            _ => return Ok(target),
        }
    }
    let started = Instant::now();
    let mut base = None;
    let mut report = Instant::now();
    resume_fetch(url, &part, &meta, None, &mut |have, len| {
        let from = *base.get_or_insert(have);
        if report.elapsed() > Duration::from_secs(2) {
            let rate = (have - from) as f64 / started.elapsed().as_secs_f64();
            eprint!(
                "\r{:5.1}%  {:.1} MB/s  {:.2} / {:.2} GB   ",
                have as f64 * 100.0 / len as f64,
                rate / 1e6,
                have as f64 / 1e9,
                len as f64 / 1e9
            );
            report = Instant::now();
        }
    })?;
    eprintln!();
    if let Some(h) = sha1 {
        if !verify_sha1(&part, h)? {
            // kept, it would be "resumed" as it is and fail here every time
            std::fs::remove_file(&part).with_context(|| format!("removing {}", part.display()))?;
            let _ = std::fs::remove_file(&meta);
            bail!("sha1 mismatch for {}; the download was deleted, try again", part.display());
        }
    }
    std::fs::rename(&part, &target)?;
    let _ = std::fs::remove_file(&meta);
    Ok(target)
}

/// Downloads `url` into `part`, resuming what is already there when the server's ETag still
/// matches the one saved in `meta`. With `expect_len`, a server that reports any other size is
/// an error before anything is fetched. `progress` gets (bytes on disk, total).
fn resume_fetch(url: &str, part: &Path, meta: &Path, expect_len: Option<u64>, progress: &mut dyn FnMut(u64, u64)) -> Result<u64> {
    let client = http::client()?;
    let head = http::probe(&client, url)?;
    if let Some(want) = expect_len {
        if head.len != want {
            bail!("{url} is {} bytes, expected {want}", head.len);
        }
    }
    let etag = head.etag.clone().unwrap_or_default();
    let mut have = part.metadata().map(|m| m.len()).unwrap_or(0);
    if have > 0 && (std::fs::read_to_string(meta).unwrap_or_default() != etag || have > head.len) {
        eprintln!("object changed, restarting");
        std::fs::remove_file(part)?;
        have = 0;
    }
    std::fs::write(meta, &etag)?;
    let mut out = OpenOptions::new().create(true).write(true).truncate(false).open(part)?;
    let mut failures = 0u32;
    let mut rewinds = 0u32;
    progress(have, head.len);
    // Bytes up to `good` were checked against the file's real length; a mismatch rewinds to here.
    let mut good = have;
    let mut next_checkpoint = have.saturating_add(CHECKPOINT_BYTES);
    while have < head.len {
        // Not append mode: after a rewind the next write must land at `have`, and truncating needs write access on Windows.
        out.seek(SeekFrom::Start(have))?;
        let mut req = client.get(url).header(header::ACCEPT_ENCODING, "identity").header(header::RANGE, format!("bytes={have}-"));
        // If-Match, not If-Range: Apple's CDN ignores If-Range and would send the new bytes as a 206
        if !etag.is_empty() {
            req = req.header(header::IF_MATCH, &etag);
        }
        let resp = match req.send() {
            Ok(r) => r,
            Err(e) => {
                retry(&mut failures, e)?;
                continue;
            }
        };
        let content_range = resp.headers().get(header::CONTENT_RANGE).and_then(|v| v.to_str().ok());
        let end = match check_range_response(resp.status().as_u16(), content_range, have, head.len) {
            RangeCheck::Ok(end) => end,
            RangeCheck::Retry(why) => {
                drop(resp);
                retry(&mut failures, why)?;
                continue;
            }
            RangeCheck::Fatal(why) => bail!("{why}"),
        };
        if let Some(tag) = resp.headers().get(header::ETAG) {
            if !etag.is_empty() && tag.as_bytes() != etag.as_bytes() {
                bail!("object changed during download (ETag mismatch)");
            }
        }
        if let Some(len) = resp.content_length() {
            if len == 0 {
                drop(resp);
                retry(&mut failures, "empty range response")?;
                continue;
            }
            if len != end - have {
                bail!("Content-Length {len} disagrees with Content-Range (expected {} bytes)", end - have);
            }
        }
        let start = have;
        let mut resp = resp;
        let mut buf = vec![0u8; 1 << 20];
        let mut rewound = false;
        loop {
            match resp.read(&mut buf) {
                Ok(0) => {
                    if have == start {
                        retry(&mut failures, "empty range response")?;
                    }
                    break;
                }
                Ok(n) => {
                    if n as u64 > end - have {
                        // A chunked response has no Content-Length to check up front.
                        // Do not let a rejected response become a resumable prefix.
                        out.set_len(start)?;
                        bail!("download exceeded the advertised Content-Range");
                    }
                    out.write_all(&buf[..n])?;
                    have += n as u64;
                    failures = 0;
                    progress(have, head.len);
                    if have >= next_checkpoint {
                        if let Checkpoint::Rewound(to) = checkpoint(&mut out, have, &mut good, head.len, &mut rewinds)? {
                            have = to;
                            rewound = true;
                            progress(have, head.len);
                            break;
                        }
                        next_checkpoint = good.saturating_add(CHECKPOINT_BYTES);
                    }
                }
                Err(e) => {
                    retry(&mut failures, e)?;
                    break;
                }
            }
        }
        if rewound {
            next_checkpoint = good.saturating_add(CHECKPOINT_BYTES);
            continue;
        }
        // End of the response: the same check, so a lost write never survives into the next request.
        if let Checkpoint::Rewound(to) = checkpoint(&mut out, have, &mut good, head.len, &mut rewinds)? {
            have = to;
            progress(have, head.len);
        }
        next_checkpoint = good.saturating_add(CHECKPOINT_BYTES);
    }
    out.sync_all()?;
    Ok(head.len)
}

fn retry(failures: &mut u32, why: impl std::fmt::Display) -> Result<()> {
    *failures += 1;
    if *failures > 20 {
        bail!("download failed: {why}");
    }
    eprintln!("\nretrying: {why}");
    std::thread::sleep(Duration::from_secs((1u64 << (*failures).min(5)).min(30)));
    Ok(())
}

/// How much is written between length checks.
const CHECKPOINT_BYTES: u64 = 64 << 20;

/// Rewinds allowed before a download gives up.
const MAX_REWINDS: u32 = 5;

/// What a checkpoint needs from the file being written.
trait Sink {
    fn flush_to_disk(&mut self) -> std::io::Result<()>;
    fn len(&self) -> std::io::Result<u64>;
    fn truncate(&mut self, len: u64) -> std::io::Result<()>;
}

impl Sink for File {
    fn flush_to_disk(&mut self) -> std::io::Result<()> {
        self.flush()?;
        self.sync_data()
    }
    fn len(&self) -> std::io::Result<u64> {
        Ok(self.metadata()?.len())
    }
    fn truncate(&mut self, len: u64) -> std::io::Result<()> {
        self.set_len(len)
    }
}

#[derive(Debug, PartialEq)]
enum Checkpoint {
    /// The file's length is what the byte counter says; `good` moved up to it.
    Verified,
    /// The file is not the length that was written. It was cut back to this offset, the last verified one.
    Rewound(u64),
}

/// A filesystem can drop a write in the middle of a stream (drvfs lost 32 KiB) while the byte counter still counts it,
/// and everything after the gap is then shifted. So every so often the file's real length is compared with `have`. On a
/// mismatch the file is truncated to `good`, the last offset where the two agreed, and the caller fetches again from there.
fn checkpoint(file: &mut impl Sink, have: u64, good: &mut u64, total: u64, rewinds: &mut u32) -> Result<Checkpoint> {
    file.flush_to_disk()?;
    let real = file.len()?;
    if real > total {
        bail!("file is {real} bytes but the server's object is {total}; refusing to keep it");
    }
    if real == have {
        *good = have;
        return Ok(Checkpoint::Verified);
    }
    *rewinds += 1;
    if *rewinds > MAX_REWINDS {
        bail!("the file keeps coming out the wrong length ({real} bytes on disk, {have} written); the filesystem is dropping writes");
    }
    eprintln!("\nfile is {real} bytes but {have} were written, going back to {good} and fetching again", good = *good);
    file.truncate(*good)?;
    Ok(Checkpoint::Rewound(*good))
}

#[derive(Debug, PartialEq)]
enum RangeCheck {
    /// Exclusive end of the response, which can be shorter than the entire object.
    Ok(u64),
    Retry(String),
    Fatal(String),
}

/// Parses `bytes START-END/TOTAL` into (start, end, total); the total is None when the server sends `*`.
fn parse_content_range(v: &str) -> Option<(u64, u64, Option<u64>)> {
    let rest = v.trim().strip_prefix("bytes")?.trim_start();
    let (range, total) = rest.split_once('/')?;
    let (start, end) = range.split_once('-')?;
    let total = match total.trim() {
        "*" => None,
        t => Some(t.parse().ok()?),
    };
    Some((start.trim().parse().ok()?, end.trim().parse().ok()?, total))
}

/// A ranged request must come back as 206 with a Content-Range that starts where it was asked to.
fn check_range_response(status: u16, content_range: Option<&str>, want_start: u64, len: u64) -> RangeCheck {
    if matches!(status, 408 | 429 | 500 | 502 | 503 | 504) {
        return RangeCheck::Retry(format!("server answered {status} to a ranged request"));
    }
    if status == StatusCode::PRECONDITION_FAILED.as_u16() {
        return RangeCheck::Fatal("the file changed on the server (its ETag no longer matches): download it again".into());
    }
    if status != StatusCode::PARTIAL_CONTENT.as_u16() {
        return RangeCheck::Fatal(format!("server answered {status} to a ranged request"));
    }
    match content_range.and_then(parse_content_range) {
        Some((_, _, Some(total))) if total != len => RangeCheck::Fatal(format!("object size changed from {len} to {total}")),
        Some((start, end, _)) if end < start || end >= len => RangeCheck::Fatal(format!("invalid byte range {start}-{end} for {len} bytes")),
        Some((start, end, _)) if start == want_start => RangeCheck::Ok(end + 1),
        Some((start, _, _)) => RangeCheck::Retry(format!("server sent bytes from {start} when {want_start} was asked for")),
        None => RangeCheck::Retry(format!("server sent no usable Content-Range ({})", content_range.unwrap_or("missing"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A file that can lose bytes: `len` is what is really there.
    struct Fake {
        len: u64,
        truncated_to: Vec<u64>,
    }

    impl Sink for Fake {
        fn flush_to_disk(&mut self) -> std::io::Result<()> {
            Ok(())
        }
        fn len(&self) -> std::io::Result<u64> {
            Ok(self.len)
        }
        fn truncate(&mut self, len: u64) -> std::io::Result<()> {
            self.len = len;
            self.truncated_to.push(len);
            Ok(())
        }
    }

    #[test]
    fn matching_length_moves_the_checkpoint_up() {
        let mut f = Fake { len: 128, truncated_to: vec![] };
        let (mut good, mut rewinds) = (64, 0);
        assert_eq!(checkpoint(&mut f, 128, &mut good, 1000, &mut rewinds).unwrap(), Checkpoint::Verified);
        assert_eq!(good, 128);
        assert!(f.truncated_to.is_empty());
    }

    #[test]
    fn lost_write_rewinds_to_the_last_good_checkpoint() {
        // 32 KiB vanished mid-stream: everything after it is shifted, so the tail cannot just be resumed.
        let mut f = Fake { len: 200 - 32, truncated_to: vec![] };
        let (mut good, mut rewinds) = (100, 0);
        assert_eq!(checkpoint(&mut f, 200, &mut good, 1000, &mut rewinds).unwrap(), Checkpoint::Rewound(100));
        assert_eq!((f.len, good, rewinds), (100, 100, 1));
    }

    #[test]
    fn gives_up_after_too_many_rewinds() {
        let mut f = Fake { len: 90, truncated_to: vec![] };
        let (mut good, mut rewinds) = (50, 0);
        for _ in 0..MAX_REWINDS {
            f.len = 90;
            assert!(matches!(checkpoint(&mut f, 100, &mut good, 1000, &mut rewinds).unwrap(), Checkpoint::Rewound(50)));
        }
        f.len = 90;
        let e = checkpoint(&mut f, 100, &mut good, 1000, &mut rewinds).unwrap_err().to_string();
        assert!(e.contains("dropping writes"), "{e}");
    }

    #[test]
    fn oversized_file_is_an_error() {
        let mut f = Fake { len: 1001, truncated_to: vec![] };
        let (mut good, mut rewinds) = (0, 0);
        assert!(checkpoint(&mut f, 1001, &mut good, 1000, &mut rewinds).is_err());
        assert!(f.truncated_to.is_empty());
    }

    #[test]
    fn real_file_is_cut_back() {
        let dir = std::env::temp_dir().join(format!("anathema-dl-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("f.part");
        let mut f = OpenOptions::new().create(true).write(true).truncate(true).open(&path).unwrap();
        f.write_all(&[0u8; 68]).unwrap();
        // The counter says 100 were written, only 68 landed, the last verified offset was 40.
        let (mut good, mut rewinds) = (40, 0);
        assert_eq!(checkpoint(&mut f, 100, &mut good, 1000, &mut rewinds).unwrap(), Checkpoint::Rewound(40));
        assert_eq!(f.metadata().unwrap().len(), 40);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn content_range_parses() {
        assert_eq!(parse_content_range("bytes 100-199/1000"), Some((100, 199, Some(1000))));
        assert_eq!(parse_content_range("bytes 0-0/*"), Some((0, 0, None)));
        assert_eq!(parse_content_range(" bytes 5-9/10 "), Some((5, 9, Some(10))));
        assert_eq!(parse_content_range("bytes */1000"), None);
        assert_eq!(parse_content_range("items 1-2/3"), None);
        assert_eq!(parse_content_range("bytes a-b/c"), None);
        assert_eq!(parse_content_range(""), None);
    }

    #[test]
    fn range_response_must_start_at_the_offset() {
        let check = |status, range| check_range_response(status, range, 100, 1000);
        assert_eq!(check(206, Some("bytes 100-999/1000")), RangeCheck::Ok(1000));
        assert_eq!(check(206, Some("bytes 100-200/*")), RangeCheck::Ok(201));
        assert!(matches!(check(206, Some("bytes 0-999/1000")), RangeCheck::Retry(_)));
        assert!(matches!(check(206, None), RangeCheck::Retry(_)));
        assert!(matches!(check(206, Some("garbage")), RangeCheck::Retry(_)));
        assert!(matches!(check(200, Some("bytes 100-999/1000")), RangeCheck::Fatal(_)));
        assert!(matches!(check(416, None), RangeCheck::Fatal(_)));
        for range in ["bytes 100-99/1000", "bytes 100-1000/*", "bytes 100-199/999"] {
            assert!(matches!(check(206, Some(range)), RangeCheck::Fatal(_)));
        }
    }

    #[test]
    fn temporary_failures_share_a_bounded_retry_budget() {
        for status in [408, 429, 500, 502, 503, 504] {
            assert!(matches!(check_range_response(status, None, 0, 100), RangeCheck::Retry(_)));
        }
        let mut failures = 20;
        assert!(retry(&mut failures, "empty range response").is_err());
    }
}

/// True when the file's sha256 is `expected`; otherwise the file is deleted and false returned.
pub fn verify_or_discard(path: &Path, expected: &str) -> Result<bool> {
    let got = hash::sha256_reader(File::open(path).with_context(|| format!("opening {}", path.display()))?, &mut |_| {})?;
    if got.eq_ignore_ascii_case(expected) {
        return Ok(true);
    }
    std::fs::remove_file(path).with_context(|| format!("removing {}", path.display()))?;
    Ok(false)
}

/// Downloads `url` to `target` unless a file with the right sha256 is already there. The data
/// goes to `<target>.part` first (resumable) and is renamed only once its size and sha256 match.
pub fn download_verified(url: &str, target: &Path, size: u64, sha256: &str, progress: &mut dyn FnMut(u64, u64)) -> Result<()> {
    if target.exists() && verify_or_discard(target, sha256)? {
        progress(size, size);
        return Ok(());
    }
    if let Some(dir) = target.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let name = target.file_name().context("download target has no file name")?.to_string_lossy().into_owned();
    let part = target.with_file_name(format!("{name}.part"));
    let meta = target.with_file_name(format!("{name}.part.etag"));
    resume_fetch(url, &part, &meta, Some(size), progress)?;
    if !verify_or_discard(&part, sha256)? {
        let _ = std::fs::remove_file(&meta);
        bail!("{url} downloaded but its sha256 is not {sha256}; the download was deleted, try again");
    }
    std::fs::rename(&part, target).with_context(|| format!("renaming {}", part.display()))?;
    let _ = std::fs::remove_file(&meta);
    Ok(())
}
