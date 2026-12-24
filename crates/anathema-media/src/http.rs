use crate::readat::ReadAt;
use anyhow::{bail, ensure, Context, Result};
use reqwest::blocking::{Client, Response};
use reqwest::{header, StatusCode};
use std::io::{self, Read as _};
use std::sync::Mutex;
use std::time::Duration;

const ATTEMPTS: u32 = 6;

/// How long an answer may stand still. When a network goes away with its adapter (a phone that is unplugged), nothing
/// ever tells the connections that were open on it, and they would wait for as long as they are let.
const SILENCE: Duration = Duration::from_secs(if cfg!(test) { 2 } else { 30 });

/// The time limit holds for the wait for an answer and for each read of one ([`body`]), not for a whole download: a slow
/// line that moves is left alone.
pub fn client() -> Result<Client> {
    Ok(Client::builder()
        .connect_timeout(Duration::from_secs(20))
        .timeout(SILENCE)
        .user_agent("anathema-media/0.1")
        .build()?)
}

/// A small file from outside: all of it or nothing, within `wait` from the first byte asked to the last, and never
/// more than `limit` bytes of it.
pub fn get_small(url: &str, limit: usize, wait: Duration) -> Result<Vec<u8>> {
    let client = Client::builder().connect_timeout(wait).timeout(wait).user_agent("anathema-media/0.1").build()?;
    // the limit on the request holds for all of it, so a line that trickles is given up on too
    let answer = client.get(url).timeout(wait).send()?.error_for_status()?;
    let mut out = vec![];
    answer.take(limit as u64 + 1).read_to_end(&mut out)?;
    ensure!(out.len() <= limit, "more than {limit} bytes");
    Ok(out)
}

/// The body of an answer, piece by piece. `seen` is told of every piece as it arrives.
fn body(mut r: Response, seen: &mut dyn FnMut(usize)) -> Result<Vec<u8>> {
    let mut out = Vec::with_capacity(r.content_length().unwrap_or(0).min(64 << 20) as usize);
    let mut buf = vec![0u8; 64 << 10];
    loop {
        match r.read(&mut buf) {
            Ok(0) => return Ok(out),
            Ok(n) => {
                out.extend_from_slice(&buf[..n]);
                seen(n);
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            // reqwest hides its own error inside: what failed here is always the network
            Err(e) => return Err(e).context(Unanswered("the answer broke off".into())),
        }
    }
}

pub fn get_bytes(client: &Client, url: &str) -> Result<Vec<u8>> {
    let mut last = None;
    for attempt in 0..ATTEMPTS {
        if attempt > 0 {
            std::thread::sleep(Duration::from_secs((1u64 << attempt).min(20)));
        }
        match client.get(url).send().and_then(|r| r.error_for_status()).map_err(Into::into).and_then(|r| body(r, &mut |_| {})) {
            Ok(b) => return Ok(b),
            Err(e) => last = Some(e),
        }
    }
    Err(last.unwrap()).with_context(|| Unanswered(format!("fetching {url}")))
}

#[derive(Debug, Clone)]
pub struct Head {
    pub len: u64,
    pub etag: Option<String>,
}

fn content_range_total(r: &Response) -> Option<u64> {
    let v = r.headers().get(header::CONTENT_RANGE)?.to_str().ok()?;
    v.rsplit('/').next()?.parse().ok()
}

pub fn probe(client: &Client, url: &str) -> Result<Head> {
    let r = client
        .get(url)
        .header(header::RANGE, "bytes=0-0")
        .header(header::ACCEPT_ENCODING, "identity")
        .send()?
        .error_for_status()?;
    if r.status() != StatusCode::PARTIAL_CONTENT {
        bail!("{url} does not serve byte ranges ({})", r.status());
    }
    let len = content_range_total(&r).context("no content range total")?;
    let etag = r.headers().get(header::ETAG).and_then(|v| v.to_str().ok()).map(str::to_owned);
    Ok(Head { len, etag })
}

/// Waits before retry `attempt` (1, 2, ...): 2, 4, 8, 16, 20, 20 s (tests: a millisecond).
fn backoff(attempt: u32) {
    let d = if cfg!(test) { Duration::from_millis(1) } else { Duration::from_secs((1u64 << attempt).min(20)) };
    std::thread::sleep(d);
}

/// `bytes A-B/TOTAL` (TOTAL may be `*`).
fn parse_content_range(v: &str) -> Option<(u64, u64, Option<u64>)> {
    let (range, total) = v.strip_prefix("bytes ")?.split_once('/')?;
    let (a, b) = range.split_once('-')?;
    Some((a.trim().parse().ok()?, b.trim().parse().ok()?, total.trim().parse().ok()))
}

/// What was asked for in vain, however often: the network or the server is away, and later the same may work.
#[derive(Debug)]
pub struct Unanswered(pub String);

impl std::fmt::Display for Unanswered {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// Whether `e` comes from the network, and not from what was downloaded or from the drive.
pub fn is_network(e: &anyhow::Error) -> bool {
    e.is::<Unanswered>() || e.chain().any(|c| c.is::<reqwest::Error>())
}

/// The server's file is no longer the one pinned by its ETag: retrying cannot help.
#[derive(Debug)]
pub struct Changed(pub String);

impl std::fmt::Display for Changed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} changed on the server (no longer ETag {}): start the download over", self.0, "pinned")
    }
}
impl std::error::Error for Changed {}

/// One attempt at bytes `start..=end`. Apple's CDN ignores If-Range (a changed file would come back as a 206 of
/// the new bytes) but honours If-Match with a 412, so the ETag is pinned with If-Match. It also answers a
/// multi-range request with the first range only, so every 206 must carry exactly the Content-Range asked for.
fn try_range(client: &Client, url: &str, start: u64, end: u64, etag: Option<&str>, seen: &mut dyn FnMut(usize)) -> Result<Vec<u8>> {
    let mut req = client
        .get(url)
        .header(header::ACCEPT_ENCODING, "identity")
        .header(header::RANGE, format!("bytes={start}-{end}"));
    if let Some(e) = etag {
        req = req.header(header::IF_MATCH, e);
    }
    let r = req.send()?;
    match r.status() {
        StatusCode::PARTIAL_CONTENT => {}
        StatusCode::PRECONDITION_FAILED => return Err(Changed(url.split('?').next().unwrap_or(url).to_string()).into()),
        s => bail!("range answered {s}"),
    }
    let cr = r.headers().get(header::CONTENT_RANGE).and_then(|v| v.to_str().ok()).map(str::to_string);
    match cr.as_deref().and_then(parse_content_range) {
        Some((a, b, _)) if a == start && b == end => {}
        _ => bail!("asked for bytes {start}-{end}, the server sent Content-Range {:?}", cr.as_deref().unwrap_or("none")),
    }
    if let (Some(want), Some(got)) = (etag, r.headers().get(header::ETAG).and_then(|v| v.to_str().ok())) {
        if want != got {
            return Err(Changed(url.split('?').next().unwrap_or(url).to_string()).into());
        }
    }
    let b = body(r, seen)?;
    ensure!(b.len() as u64 == end - start + 1, "short range {} of {}", b.len(), end - start + 1);
    Ok(b)
}

/// Bytes `start..=end`, retried up to six times; a changed file ([`Changed`]) is not retried.
pub fn fetch_range(client: &Client, url: &str, start: u64, end: u64, etag: Option<&str>) -> Result<Vec<u8>> {
    fetch_range_seen(client, url, start, end, etag, &|_| {})
}

/// [`fetch_range`], telling `seen` how many bytes arrived, as they do; those of an attempt that failed are taken back.
fn fetch_range_seen(client: &Client, url: &str, start: u64, end: u64, etag: Option<&str>, seen: &dyn Fn(i64)) -> Result<Vec<u8>> {
    let mut last = None;
    for attempt in 0..ATTEMPTS {
        if attempt > 0 {
            backoff(attempt);
        }
        let mut came = 0;
        let r = try_range(client, url, start, end, etag, &mut |n| {
            came += n as i64;
            seen(n as i64);
        });
        if r.is_err() {
            seen(-came);
        }
        match r {
            Ok(v) => return Ok(v),
            Err(e) if e.is::<Changed>() => return Err(e),
            Err(e) => last = Some(e),
        }
    }
    Err(last.unwrap()).with_context(|| Unanswered(format!("range {start}-{end} of {}", url.split('?').next().unwrap_or(url))))
}

/// Biggest single request a large read is split into: a failure costs one block's retry, not the whole read.
pub const RETRY_BLOCK: u64 = 4 << 20;

/// Bytes `start..=end` as requests of at most [`RETRY_BLOCK`], each retried on its own.
pub fn fetch_blocks(client: &Client, url: &str, start: u64, end: u64, etag: Option<&str>) -> Result<Vec<u8>> {
    fetch_blocks_seen(client, url, start, end, etag, &|_| {})
}

/// [`fetch_blocks`], telling `seen` how many bytes arrived, as they do. After an error all of them are taken back.
pub fn fetch_blocks_seen(client: &Client, url: &str, start: u64, end: u64, etag: Option<&str>, seen: &dyn Fn(i64)) -> Result<Vec<u8>> {
    let mut out = Vec::with_capacity((end - start + 1) as usize);
    let mut at = start;
    while at <= end {
        let stop = (at + RETRY_BLOCK - 1).min(end);
        match fetch_range_seen(client, url, at, stop, etag, seen) {
            Ok(v) => out.extend(v),
            Err(e) => {
                seen(-(out.len() as i64));
                return Err(e);
            }
        }
        at = stop + 1;
    }
    Ok(out)
}

struct Chunk {
    start: u64,
    data: Vec<u8>,
}

/// Chunks kept by [`Remote`]; reads that jump around (UDIF tables, HFS+ and APFS trees) reuse them.
const CACHE_CHUNKS: usize = 64;

pub struct Remote {
    client: Client,
    url: String,
    head: Head,
    /// Most recently used last.
    chunks: Mutex<Vec<Chunk>>,
    requests: std::sync::atomic::AtomicU64,
    bytes: std::sync::atomic::AtomicU64,
}

/// Reads this small are fetched exactly and not cached: a walk over a stream's chunk headers (16 bytes each, one
/// after the other) through the 1 MiB windows would download the whole stream (all 3.7 GB of the Rosetta patch
/// for its ~16,000 headers).
const EXACT_MAX: usize = 16;

impl Remote {
    pub fn open(client: Client, url: &str) -> Result<Self> {
        let head = probe(&client, url)?;
        Ok(Self {
            client,
            url: url.to_string(),
            head,
            chunks: Mutex::new(Vec::new()),
            requests: Default::default(),
            bytes: Default::default(),
        })
    }

    /// Requests made and bytes fetched so far.
    pub fn fetched(&self) -> (u64, u64) {
        use std::sync::atomic::Ordering::Relaxed;
        (self.requests.load(Relaxed), self.bytes.load(Relaxed))
    }

    fn count(&self, n: u64) {
        use std::sync::atomic::Ordering::Relaxed;
        self.requests.fetch_add(n.div_ceil(RETRY_BLOCK), Relaxed);
        self.bytes.fetch_add(n, Relaxed);
    }
    pub fn etag(&self) -> Option<&str> {
        self.head.etag.as_deref()
    }
}

impl Drop for Remote {
    fn drop(&mut self) {
        let (r, b) = self.fetched();
        if r > 0 {
            eprintln!("{}: {r} requests, {:.3} GB", self.url.split('?').next().unwrap_or("").rsplit('/').next().unwrap_or(""), b as f64 / 1e9);
        }
    }
}

impl ReadAt for Remote {
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
        if offset >= self.head.len || buf.is_empty() {
            return Ok(0);
        }
        if buf.len() <= EXACT_MAX {
            let want = (buf.len() as u64).min(self.head.len - offset);
            let hit = self.chunks.lock().unwrap().iter().find(|c| offset >= c.start && offset + want <= c.start + c.data.len() as u64).map(|c| c.data[(offset - c.start) as usize..(offset - c.start + want) as usize].to_vec());
            let data = match hit {
                Some(d) => d,
                None => {
                    let d = fetch_range(&self.client, &self.url, offset, offset + want - 1, self.head.etag.as_deref()).map_err(|e| io::Error::other(format!("{e:#}")))?;
                    self.count(want);
                    d
                }
            };
            buf[..data.len()].copy_from_slice(&data);
            return Ok(data.len());
        }
        if buf.len() >= (1 << 20) {
            // Big sequential reads go straight through: caching them only costs memory.
            let want = (buf.len() as u64).min(32 << 20).min(self.head.len - offset);
            let data = fetch_blocks(&self.client, &self.url, offset, offset + want - 1, self.head.etag.as_deref())
                .map_err(|e| io::Error::other(format!("{e:#}")))?;
            self.count(want);
            let n = data.len().min(buf.len());
            buf[..n].copy_from_slice(&data[..n]);
            return Ok(n);
        }
        let mut cs = self.chunks.lock().unwrap();
        let hit = cs.iter().position(|c| offset >= c.start && offset < c.start + c.data.len() as u64);
        let i = match hit {
            Some(i) => {
                let c = cs.remove(i);
                cs.push(c);
                cs.len() - 1
            }
            None => {
                // Small reads fetch an aligned 1 MiB window, big ones fetch what they ask for (max 32 MiB).
                let (start, want) = if buf.len() < (1 << 20) {
                    let s = offset & !((1u64 << 20) - 1);
                    (s, (offset + buf.len() as u64 - s).max(1 << 20))
                } else {
                    (offset, (buf.len() as u64).min(32 << 20))
                };
                let end = (start + want).min(self.head.len) - 1;
                let data = fetch_blocks(&self.client, &self.url, start, end, self.head.etag.as_deref())
                    .map_err(|e| io::Error::other(format!("{e:#}")))?;
                self.count(end - start + 1);
                if cs.len() >= CACHE_CHUNKS {
                    cs.remove(0);
                }
                cs.push(Chunk { start, data });
                cs.len() - 1
            }
        };
        let c = &cs[i];
        let o = (offset - c.start) as usize;
        let n = buf.len().min(c.data.len() - o);
        buf[..n].copy_from_slice(&c.data[o..o + n]);
        Ok(n)
    }
    fn len(&self) -> u64 {
        self.head.len
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write as _;
    use std::sync::Arc;

    #[test]
    fn a_network_that_is_away_is_told_from_a_changed_file() {
        // nobody listens there any more
        let gone = { std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap() };
        let c = client().unwrap();
        let url = format!("http://{gone}/f");
        assert!(is_network(&fetch_range(&c, &url, 0, 9, None).unwrap_err()));
        assert!(is_network(&probe(&c, &url).unwrap_err()));
        // still known under what callers add, and when the server answers with an error
        assert!(is_network(&fetch_range(&c, &url, 0, 9, None).context("extracting the system").context("unpacking").unwrap_err()));
        let (url, _) = serve(vec![1; 100], "\"a\"", "");
        let e = fetch_range(&c, &url, 0, 9, Some("\"b\"")).unwrap_err();
        assert!(e.is::<Changed>() && !is_network(&e), "{e:#}");
        assert!(!is_network(&anyhow::anyhow!("block 3 keeps failing Apple's chunk list")));
        assert!(!is_network(&std::io::Error::from(std::io::ErrorKind::StorageFull).into()));
    }

    /// A one-file HTTP server for range requests. `quirk` bends it the way a CDN can: "first-only" answers with the
    /// first range of a request and ignores the rest of a multi-range one, "shifted" sends the wrong Content-Range,
    /// "flaky" fails every other request with a 503. If-Range is ignored (as Apple's CDN does); If-Match is honoured.
    fn serve(data: Vec<u8>, etag: &'static str, quirk: &'static str) -> (String, Arc<std::sync::atomic::AtomicU32>) {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/f", l.local_addr().unwrap());
        let hits = Arc::new(std::sync::atomic::AtomicU32::new(0));
        let h = hits.clone();
        std::thread::spawn(move || {
            for c in l.incoming() {
                let Ok(mut c) = c else { return };
                let n = h.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let mut req = Vec::new();
                let mut b = [0u8; 1];
                while !req.ends_with(b"\r\n\r\n") && c.read(&mut b).unwrap_or(0) == 1 {
                    req.push(b[0]);
                }
                let req = String::from_utf8_lossy(&req).to_lowercase();
                let hdr = |k: &str| req.lines().find_map(|l| l.strip_prefix(&format!("{k}: ")).map(|v| v.trim().to_string()));
                let mut out = Vec::new();
                if hdr("if-match").is_some_and(|m| m != etag.to_lowercase()) {
                    out.extend(b"HTTP/1.1 412 Precondition Failed\r\ncontent-length: 0\r\nconnection: close\r\n\r\n");
                } else if quirk == "flaky" && n % 2 == 1 {
                    out.extend(b"HTTP/1.1 503 Busy\r\ncontent-length: 0\r\nconnection: close\r\n\r\n");
                } else {
                    let r = hdr("range").unwrap();
                    let first = r.trim_start_matches("bytes=").split(',').next().unwrap().to_string();
                    let (a, b) = first.split_once('-').unwrap();
                    let (a, b): (u64, u64) = (a.parse().unwrap(), b.parse().unwrap());
                    let (sa, sb) = if quirk == "shifted" { (a + 1, b + 1) } else { (a, b) };
                    let body = &data[sa as usize..=sb as usize];
                    out.extend(format!("HTTP/1.1 206 Partial Content\r\ncontent-range: bytes {sa}-{sb}/{}\r\netag: {etag}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n", data.len(), body.len()).as_bytes());
                    out.extend(body);
                }
                let _ = c.write_all(&out);
            }
        });
        (url, hits)
    }

    fn data() -> Vec<u8> {
        (0..100_000u32).map(|i| (i % 253) as u8).collect()
    }

    #[test]
    fn a_range_comes_back_checked() {
        let d = data();
        let (url, _) = serve(d.clone(), "\"v1\"", "");
        let c = client().unwrap();
        assert_eq!(fetch_range(&c, &url, 10, 99, Some("\"v1\"")).unwrap(), &d[10..100]);
        let r = Remote::open(c, &url).unwrap();
        assert_eq!(r.len(), d.len() as u64);
        assert_eq!(r.read_vec(50_000, 3000).unwrap(), &d[50_000..53_000]);
    }

    /// A network adapter that is pulled out leaves its connections open and silent. (They were waited for ten minutes.)
    #[test]
    fn a_silent_answer_is_given_up_and_asked_for_again_and_a_slow_one_is_not() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/f", l.local_addr().unwrap());
        std::thread::spawn(move || {
            let mut open = vec![];
            for (n, c) in l.incoming().enumerate() {
                let mut c = c.unwrap();
                let mut b = [0u8; 4096];
                let _ = c.read(&mut b);
                let _ = c.write_all(b"HTTP/1.1 206 Partial Content\r\ncontent-range: bytes 0-9/10\r\ncontent-length: 10\r\n\r\nabcd");
                if n > 0 {
                    // slower altogether than the longest silence, but never silent for that long
                    for p in [&b"ef"[..], b"gh", b"ij"] {
                        std::thread::sleep(SILENCE / 2);
                        let _ = c.write_all(p);
                    }
                }
                open.push(c);
            }
        });
        let t = std::time::Instant::now();
        let (now, most) = (std::cell::Cell::new(0i64), std::cell::Cell::new(0i64));
        let got = fetch_blocks_seen(&client().unwrap(), &url, 0, 9, None, &|n| {
            now.set(now.get() + n);
            most.set(most.get().max(now.get()));
        });
        assert_eq!(got.unwrap(), b"abcdefghij");
        assert_eq!((now.get(), most.get()), (10, 10), "what the broken attempt brought is not counted twice");
        assert!(t.elapsed() < SILENCE * 4, "{:?}", t.elapsed());
    }

    #[test]
    fn a_header_walk_fetches_headers_not_windows() {
        // 16 byte reads 5000 bytes apart, the way a chunk header walk goes: exact requests, no 1 MiB windows
        let d: Vec<u8> = (0..3_000_000u32).map(|i| (i % 249) as u8).collect();
        let (url, _) = serve(d.clone(), "\"v1\"", "");
        let r = Remote::open(client().unwrap(), &url).unwrap();
        for k in 0..100u64 {
            assert_eq!(r.read_vec(k * 5000, 16).unwrap(), &d[(k * 5000) as usize..(k * 5000 + 16) as usize]);
        }
        assert_eq!(r.fetched(), (100, 1600));
    }

    #[test]
    fn a_changed_file_is_refused_without_retries() {
        let (url, hits) = serve(data(), "\"v2\"", "");
        let c = client().unwrap();
        let e = fetch_range(&c, &url, 0, 9, Some("\"v1\"")).unwrap_err();
        assert!(e.is::<Changed>(), "{e:#}");
        assert_eq!(hits.load(std::sync::atomic::Ordering::SeqCst), 1);
    }

    #[test]
    fn the_wrong_content_range_is_not_taken() {
        let (url, hits) = serve(data(), "\"v1\"", "shifted");
        let c = client().unwrap();
        let e = fetch_range(&c, &url, 0, 9, Some("\"v1\"")).unwrap_err();
        assert!(format!("{e:#}").contains("Content-Range"), "{e:#}");
        assert_eq!(hits.load(std::sync::atomic::Ordering::SeqCst), ATTEMPTS);
    }

    #[test]
    fn big_reads_retry_block_by_block() {
        let d: Vec<u8> = (0..(RETRY_BLOCK as usize * 2 + 5)).map(|i| (i % 251) as u8).collect();
        let (url, hits) = serve(d.clone(), "\"v1\"", "flaky");
        let c = client().unwrap();
        let got = fetch_blocks(&c, &url, 0, d.len() as u64 - 1, Some("\"v1\"")).unwrap();
        assert!(got == d);
        // three blocks; every other request fails: the first block goes through, the other two fail once and are
        // asked for again on their own (five requests, the whole range is never asked for twice)
        assert_eq!(hits.load(std::sync::atomic::Ordering::SeqCst), 5);
    }
}
