//! A remote file kept on disk block by block: only the blocks something asked for are downloaded, each is checked
//! against Apple's chunk list (SHA-256 per 10 MiB of InstallAssistant.pkg) before it is kept, and the store
//! survives a stop: a re-run takes what is there and asks the server for the rest only.
//!
//! On disk, in its own folder: `data` (a sparse file the size of the remote one, each kept block at its own
//! offset), `have` (the index of every kept block, one per line, appended after the block's bytes are synced) and
//! `meta` (what the store holds: url, size, ETag, block layout). Another ETag or size starts the store over.
//!
//! Blocks can also come from somewhere else than the server ([`Store::open_offline`], [`Store::put`]: the copy on
//! the installer's USB drive). Such a store has no ETag, and takes the server's once something is asked of it.
//!
//! Reads ([`ReadAt`]) wait for a block another thread is fetching instead of fetching it twice, and missing
//! neighbours are joined into one request (at most `max_request` bytes). [`Store::ensure`] fetches a plan's blocks
//! on several connections ahead of the readers.

use crate::http;
use crate::readat::ReadAt;
use anyhow::{bail, ensure, Context, Result};
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

#[cfg(target_os = "linux")]
mod kept;
#[cfg(target_os = "linux")]
pub use kept::Found;

/// Block size when there is no chunk list (the KDK on GitHub).
pub const PLAIN_BLOCK: u64 = 4 << 20;
/// Neighbouring missing blocks are fetched and kept together up to this. What is on its way when the connection breaks
/// is lost, once for each connection, and Apple's own blocks are 10 MB: joining more of them only loses more (it was
/// 64 MB, on four connections: minutes of a slow line).
pub const MAX_REQUEST: u64 = 8 << 20;

/// How often [`Store::ensure`] tells of bytes that arrive, between the ends of blocks.
const TELL: Duration = Duration::from_millis(if cfg!(test) { 2 } else { 250 });

#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    Missing,
    Fetching,
    Have,
}

/// Bytes and requests a store has used the network for (and blocks it took from disk).
#[derive(Default, Debug, Clone, Copy)]
pub struct Stats {
    pub requests: u64,
    pub bytes: u64,
    pub blocks_fetched: u64,
    pub blocks_on_disk: u64,
}

pub struct Store {
    dir: PathBuf,
    url: String,
    len: u64,
    etag: Option<String>,
    client: Mutex<Option<reqwest::blocking::Client>>,
    /// start of every block, then `len`
    bounds: Vec<u64>,
    hashes: Option<Vec<[u8; 32]>>,
    data: std::fs::File,
    log: Mutex<std::fs::File>,
    state: Mutex<Vec<State>>,
    changed: Condvar,
    max_run: usize,
    requests: AtomicU64,
    bytes: AtomicU64,
    fetched: AtomicU64,
    from_disk: AtomicU64,
    stopped: std::sync::atomic::AtomicBool,
    /// a second copy of the blocks that outlives this store ([`Store::keep_copies`])
    #[cfg(target_os = "linux")]
    copies: std::sync::OnceLock<kept::Copies>,
}

/// `integrityDataV1` ("CNKL"): one (length, SHA-256) per consecutive chunk of the file.
pub fn chunklist(d: &[u8], size: u64) -> Result<Vec<(u32, [u8; 32])>> {
    ensure!(d.len() >= 36 && &d[..4] == b"CNKL", "not a chunk list");
    let word = |at: usize| u64::from_le_bytes(d[at..at + 8].try_into().unwrap()) as usize;
    let (count, offset) = (word(12), word(20));
    let entries = count.checked_mul(36).and_then(|n| d.get(offset..offset.checked_add(n)?)).context("the chunk list is cut short")?;
    let list: Vec<(u32, [u8; 32])> = entries.chunks_exact(36).map(|e| (u32::from_le_bytes(e[..4].try_into().unwrap()), e[4..].try_into().unwrap())).collect();
    let total: u64 = list.iter().map(|c| c.0 as u64).sum();
    ensure!(total == size, "the chunk list covers {total} bytes, the file has {size}");
    Ok(list)
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// How `meta` names the block layout: `chunklist <SHA-256 over the list>` or `plain <block size>`.
pub fn layout_id(chunks: Option<&[(u32, [u8; 32])]>) -> String {
    match chunks {
        Some(c) => format!("chunklist {}", hex(&Sha256::digest(c.iter().flat_map(|(n, h)| n.to_le_bytes().into_iter().chain(h.iter().copied())).collect::<Vec<u8>>()))),
        None => format!("plain {PLAIN_BLOCK}"),
    }
}

/// The `meta` file: `key value` lines.
fn meta_text(url: &str, len: u64, etag: Option<&str>, layout: &str) -> String {
    format!("url {url}\nlen {len}\netag {}\nlayout {layout}\n", etag.unwrap_or(""))
}

fn meta_get<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    text.lines().find_map(|l| l.strip_prefix(key)?.strip_prefix(' '))
}

impl Store {
    /// Opens (or starts) the store in `dir` for `url`. `chunks` is Apple's chunk list when there is one; without
    /// it the blocks are [`PLAIN_BLOCK`] and only checked by what reads them. The server is asked for the size and
    /// ETag; a store made for another size or ETag is emptied.
    pub fn open(dir: &Path, url: &str, chunks: Option<Vec<(u32, [u8; 32])>>) -> Result<Store> {
        let client = http::client()?;
        let head = http::probe(&client, url)?;
        Self::create(dir, url, head.len, head.etag, chunks, Some(client))
    }

    /// Opens (or starts) the store for a file whose size and layout are already known, without asking the server:
    /// for blocks that come from somewhere else ([`Store::put`]). A store of that size and layout is kept as it is.
    pub fn open_offline(dir: &Path, url: &str, len: u64, chunks: Option<Vec<(u32, [u8; 32])>>) -> Result<Store> {
        let old = std::fs::read_to_string(dir.join("meta")).unwrap_or_default();
        let same = meta_get(&old, "len") == Some(len.to_string().as_str()) && meta_get(&old, "layout") == Some(layout_id(chunks.as_deref()).as_str());
        let etag = same.then(|| meta_get(&old, "etag")).flatten().filter(|e| !e.is_empty()).map(str::to_string);
        Self::create(dir, url, len, etag, chunks, None)
    }

    /// Opens a store as it was left, without asking the server anything until a block is missing.
    pub fn open_existing(dir: &Path) -> Result<Store> {
        let meta = std::fs::read_to_string(dir.join("meta")).with_context(|| format!("{} is not a download store", dir.display()))?;
        let url = meta_get(&meta, "url").context("store meta has no url")?.to_string();
        let len: u64 = meta_get(&meta, "len").context("store meta has no len")?.parse()?;
        let etag = meta_get(&meta, "etag").filter(|e| !e.is_empty()).map(str::to_string);
        let chunks = match std::fs::read(dir.join("chunklist")) {
            Ok(d) => Some(chunklist(&d, len)?),
            Err(_) => None,
        };
        Self::create(dir, &url, len, etag, chunks, None)
    }

    /// One [`Store`] per folder in this process, opened as it was left: every reader of the same download shares
    /// its block states (two instances would fetch the same blocks twice).
    pub fn shared(dir: &Path) -> Result<std::sync::Arc<Store>> {
        static OPEN: Mutex<Vec<(PathBuf, std::sync::Weak<Store>)>> = Mutex::new(Vec::new());
        let key = std::path::absolute(dir)?;
        let mut open = OPEN.lock().unwrap();
        open.retain(|(_, w)| w.strong_count() > 0);
        if let Some(s) = open.iter().find(|(p, _)| *p == key).and_then(|(_, w)| w.upgrade()) {
            return Ok(s);
        }
        let s = std::sync::Arc::new(Self::open_existing(dir)?);
        open.push((key, std::sync::Arc::downgrade(&s)));
        Ok(s)
    }

    /// What the store holds (size, ETag, block layout), without the url: the same file from another mirror is the
    /// same input.
    pub fn identity(dir: &Path) -> Result<String> {
        let meta = std::fs::read_to_string(dir.join("meta"))?;
        Ok(["len", "etag", "layout"].iter().map(|k| meta_get(&meta, k).unwrap_or("")).collect::<Vec<_>>().join(" "))
    }

    pub fn is_store(dir: &Path) -> bool {
        dir.join("meta").is_file() && dir.join("data").is_file()
    }

    fn create(dir: &Path, url: &str, len: u64, etag: Option<String>, chunks: Option<Vec<(u32, [u8; 32])>>, client: Option<reqwest::blocking::Client>) -> Result<Store> {
        ensure!(len > 0, "{url} is empty");
        std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
        let layout = layout_id(chunks.as_deref());
        let (bounds, hashes) = match &chunks {
            Some(c) => {
                let mut b = Vec::with_capacity(c.len() + 1);
                let mut at = 0u64;
                for (n, _) in c {
                    b.push(at);
                    at += *n as u64;
                }
                b.push(len);
                (b, Some(c.iter().map(|x| x.1).collect::<Vec<_>>()))
            }
            None => {
                let mut b: Vec<u64> = (0..len.div_ceil(PLAIN_BLOCK)).map(|i| i * PLAIN_BLOCK).collect();
                b.push(len);
                (b, None)
            }
        };
        let meta = meta_text(url, len, etag.as_deref(), &layout);
        let old = std::fs::read_to_string(dir.join("meta")).unwrap_or_default();
        let same = |k: &str| meta_get(&old, k) == meta_get(&meta, k);
        // (no ETag on record: filled without the server ([`Store::open_offline`]), so there is none to have changed)
        if !(same("len") && (same("etag") || meta_get(&old, "etag") == Some("")) && same("layout")) {
            // another file (or another version of it): nothing kept so far is any use
            let _ = std::fs::remove_file(dir.join("data"));
            let _ = std::fs::remove_file(dir.join("have"));
            let _ = std::fs::remove_file(dir.join("copies"));
        }
        if let Some(c) = &chunks {
            let mut raw = b"CNKL".to_vec();
            raw.extend([36, 0, 0, 0, 1, 1, 2, 0]);
            for n in [c.len() as u64, 36, 36] {
                raw.extend(n.to_le_bytes());
            }
            for (n, h) in c {
                raw.extend(n.to_le_bytes());
                raw.extend(h);
            }
            std::fs::write(dir.join("chunklist"), raw)?;
        }
        std::fs::write(dir.join("meta"), &meta)?;
        let data = std::fs::OpenOptions::new().read(true).write(true).create(true).truncate(false).open(dir.join("data"))?;
        crate::sparse::mark(&data).ok();
        if data.metadata()?.len() != len {
            data.set_len(len)?;
        }
        let blocks = bounds.len() - 1;
        let mut state = vec![State::Missing; blocks];
        for i in std::fs::read_to_string(dir.join("have")).unwrap_or_default().lines().filter_map(|l| l.trim().parse::<usize>().ok()) {
            if i < blocks {
                state[i] = State::Have;
            }
        }
        let log = std::fs::OpenOptions::new().append(true).create(true).open(dir.join("have"))?;
        let avg = (len / blocks as u64).max(1);
        Ok(Store {
            dir: dir.to_path_buf(),
            url: url.to_string(),
            len,
            etag,
            client: Mutex::new(client),
            bounds,
            hashes,
            data,
            log: Mutex::new(log),
            state: Mutex::new(state),
            changed: Condvar::new(),
            max_run: (MAX_REQUEST / avg).max(1) as usize,
            requests: AtomicU64::new(0),
            bytes: AtomicU64::new(0),
            fetched: AtomicU64::new(0),
            from_disk: AtomicU64::new(0),
            stopped: std::sync::atomic::AtomicBool::new(false),
            #[cfg(target_os = "linux")]
            copies: std::sync::OnceLock::new(),
        })
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }
    pub fn etag(&self) -> Option<&str> {
        self.etag.as_deref()
    }
    pub fn verified(&self) -> bool {
        self.hashes.is_some()
    }

    pub fn stats(&self) -> Stats {
        Stats {
            requests: self.requests.load(Ordering::Relaxed),
            bytes: self.bytes.load(Ordering::Relaxed),
            blocks_fetched: self.fetched.load(Ordering::Relaxed),
            blocks_on_disk: self.from_disk.load(Ordering::Relaxed),
        }
    }

    fn block_of(&self, off: u64) -> usize {
        self.bounds.partition_point(|&b| b <= off) - 1
    }

    /// The blocks covering `ranges` (`[start, end)` byte ranges), in order, each once.
    pub fn blocks_for(&self, ranges: &[(u64, u64)]) -> Vec<usize> {
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        for &(a, b) in ranges {
            if b <= a || a >= self.len {
                continue;
            }
            for i in self.block_of(a)..=self.block_of(b.min(self.len) - 1) {
                if seen.insert(i) {
                    out.push(i);
                }
            }
        }
        out
    }

    /// Bytes of `blocks` (what fetching them all costs at most).
    pub fn block_bytes(&self, blocks: &[usize]) -> u64 {
        blocks.iter().map(|&i| self.bounds[i + 1] - self.bounds[i]).sum()
    }

    /// Bytes of `blocks` that are not on disk yet.
    pub fn missing_bytes(&self, blocks: &[usize]) -> u64 {
        let st = self.state.lock().unwrap();
        blocks.iter().filter(|&&i| st[i] != State::Have).map(|&i| self.bounds[i + 1] - self.bounds[i]).sum()
    }

    fn client(&self) -> Result<reqwest::blocking::Client> {
        let mut c = self.client.lock().unwrap();
        if c.is_none() {
            *c = Some(http::client()?);
        }
        Ok(c.as_ref().unwrap().clone())
    }

    /// Fetches blocks `a..b` (all marked Fetching by the caller) together, checks them, keeps them. `seen` is told how
    /// many of their bytes arrived, as they do; after an error they are all taken back.
    fn fetch_run(&self, a: usize, b: usize, seen: &dyn Fn(i64)) -> Result<()> {
        let client = self.client()?;
        let (off, end) = (self.bounds[a], self.bounds[b]);
        let mut tries = 0;
        let data = loop {
            let data = http::fetch_blocks_seen(&client, &self.url, off, end - 1, self.etag.as_deref(), seen)?;
            self.requests.fetch_add((end - off).div_ceil(http::RETRY_BLOCK), Ordering::Relaxed);
            self.bytes.fetch_add(end - off, Ordering::Relaxed);
            let bad = self.hashes.as_ref().and_then(|h| (a..b).find(|&i| Sha256::digest(&data[(self.bounds[i] - off) as usize..(self.bounds[i + 1] - off) as usize])[..] != h[i][..]));
            if bad.is_some() {
                seen(-(data.len() as i64));
            }
            match bad {
                None => break data,
                // a damaged transfer is asked for again (twice), then the run fails
                Some(i) if tries < 2 => {
                    tries += 1;
                    eprintln!("block {i} does not match Apple's chunk list, fetching it again");
                }
                Some(i) => bail!("block {i} of {} keeps failing Apple's chunk list", self.url.split('?').next().unwrap_or("")),
            }
        };
        self.keep(a, b, &data).inspect_err(|_| seen(-(data.len() as i64)))?;
        self.fetched.fetch_add((b - a) as u64, Ordering::Relaxed);
        #[cfg(target_os = "linux")]
        self.copy_blocks(a, b, &data);
        Ok(())
    }

    /// Writes blocks `a..b` (their bytes, already checked) and then says so in the log.
    fn keep(&self, a: usize, b: usize, data: &[u8]) -> Result<()> {
        let off = self.bounds[a];
        #[cfg(unix)]
        std::os::unix::fs::FileExt::write_all_at(&self.data, data, off)?;
        #[cfg(windows)]
        {
            let mut at = 0usize;
            while at < data.len() {
                at += std::os::windows::fs::FileExt::seek_write(&self.data, &data[at..], off + at as u64)?;
            }
        }
        // the bytes are on disk before the log says so: a crash loses at most the blocks in flight
        self.data.sync_data()?;
        {
            let mut log = self.log.lock().unwrap();
            let mut t = String::new();
            for i in a..b {
                t += &format!("{i}\n");
            }
            log.write_all(t.as_bytes())?;
            log.flush()?;
        }
        Ok(())
    }

    /// Keeps the block that starts at `offset`, with bytes from somewhere else than the server. They are checked
    /// against the chunk list when there is one (the caller checks them when there is not). Nothing happens to a
    /// block that is already there.
    pub fn put(&self, offset: u64, data: &[u8]) -> Result<()> {
        ensure!(offset < self.len, "there is no block at {offset}");
        let i = self.block_of(offset);
        ensure!(self.bounds[i] == offset && self.bounds[i + 1] - offset == data.len() as u64, "{offset}+{} is not a block of this store", data.len());
        if let Some(h) = &self.hashes {
            ensure!(Sha256::digest(data)[..] == h[i][..], "block {i} does not match Apple's chunk list");
        }
        {
            let mut st = self.state.lock().unwrap();
            if st[i] != State::Missing {
                return Ok(());
            }
            st[i] = State::Fetching;
        }
        let r = self.keep(i, i + 1, data);
        self.finish(i, i + 1, r.is_ok());
        r
    }

    /// Where block `i` of [`Store::blocks_for`] is: (offset, length).
    pub fn block_span(&self, i: usize) -> (u64, u64) {
        (self.bounds[i], self.bounds[i + 1] - self.bounds[i])
    }

    fn finish(&self, a: usize, b: usize, ok: bool) {
        let mut st = self.state.lock().unwrap();
        for s in &mut st[a..b] {
            *s = if ok { State::Have } else { State::Missing };
        }
        drop(st);
        self.changed.notify_all();
    }

    /// Makes blocks `a..b` present: fetches the missing ones (joined into runs), waits for those another thread
    /// is fetching.
    fn present(&self, a: usize, b: usize) -> Result<()> {
        loop {
            let mut st = self.state.lock().unwrap();
            let Some(i) = (a..b).find(|&i| st[i] != State::Have) else { return Ok(()) };
            if st[i] == State::Fetching {
                drop(self.changed.wait(st).unwrap());
                continue;
            }
            let mut y = i;
            while y < b && y - i < self.max_run && st[y] == State::Missing {
                st[y] = State::Fetching;
                y += 1;
            }
            let x = i;
            drop(st);
            let r = self.fetch_run(x, y, &|_| {});
            self.finish(x, y, r.is_ok());
            r?;
        }
    }

    /// Fetches every block of `ranges` that is not on disk, on `threads` connections (runs of neighbours share a
    /// request). `progress` gets (bytes of the plan that are here, bytes of the plan); a few that were still on their way
    /// can be lost again with a connection. Readers may read meanwhile.
    pub fn ensure(&self, ranges: &[(u64, u64)], threads: usize, progress: &mut (dyn FnMut(u64, u64) + Send)) -> Result<()> {
        self.stopped.store(false, Ordering::Relaxed);
        let blocks = self.blocks_for(ranges);
        let total = self.block_bytes(&blocks);
        // the plan's bytes that are here, kept already or not yet. One number, read where it is told: it never goes back
        // but for bytes that are really lost
        let here = AtomicI64::new((total - self.missing_bytes(&blocks)) as i64);
        let next = Mutex::new(0usize);
        let err: Mutex<Option<anyhow::Error>> = Mutex::new(None);
        let progress = Mutex::new(progress);
        let told = Mutex::new(Instant::now());
        let tell = || {
            let mut progress = progress.lock().unwrap();
            progress((here.load(Ordering::Relaxed).max(0) as u64).min(total), total);
        };
        tell();
        std::thread::scope(|s| {
            for _ in 0..threads.max(1) {
                s.spawn(|| loop {
                    if err.lock().unwrap().is_some() || self.stopped.load(Ordering::Relaxed) {
                        return;
                    }
                    // the next missing block of the plan, and its missing neighbours (in plan order)
                    let run = {
                        let mut k = next.lock().unwrap();
                        let mut st = self.state.lock().unwrap();
                        while *k < blocks.len() && st[blocks[*k]] != State::Missing {
                            *k += 1;
                        }
                        if *k == blocks.len() {
                            None
                        } else {
                            let a = blocks[*k];
                            let mut b = a;
                            while *k < blocks.len() && blocks[*k] == b && b - a < self.max_run && st[b] == State::Missing {
                                st[b] = State::Fetching;
                                b += 1;
                                *k += 1;
                            }
                            Some((a, b))
                        }
                    };
                    let Some((a, b)) = run else { return };
                    let r = self.fetch_run(a, b, &|n| {
                        here.fetch_add(n, Ordering::Relaxed);
                        // blocks are big: a slow line would seem to stand still for minutes between two of them
                        if let Some(mut last) = told.try_lock().ok().filter(|t| t.elapsed() >= TELL) {
                            *last = Instant::now();
                            tell();
                        }
                    });
                    self.finish(a, b, r.is_ok());
                    match r {
                        Ok(()) => tell(),
                        Err(e) => {
                            err.lock().unwrap().get_or_insert(e);
                            return;
                        }
                    }
                });
            }
        });
        // blocks another reader was fetching when the plan got to them
        if let Some(e) = err.into_inner().unwrap() {
            return Err(e);
        }
        if self.stopped.load(Ordering::Relaxed) {
            bail!("stopped");
        }
        for &i in &blocks {
            self.present(i, i + 1)?;
        }
        Ok(())
    }

    /// Makes a running [`Store::ensure`] stop after the requests in flight (its caller gave up).
    pub fn stop(&self) {
        self.stopped.store(true, Ordering::Relaxed);
    }

    /// True when every block of `ranges` is on disk.
    pub fn has(&self, ranges: &[(u64, u64)]) -> bool {
        let blocks = self.blocks_for(ranges);
        self.missing_bytes(&blocks) == 0
    }
}

impl ReadAt for Store {
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> std::io::Result<usize> {
        if offset >= self.len || buf.is_empty() {
            return Ok(0);
        }
        let n = buf.len().min((self.len - offset) as usize);
        let (a, b) = (self.block_of(offset), self.block_of(offset + n as u64 - 1) + 1);
        let all_there = { self.state.lock().unwrap()[a..b].iter().all(|s| *s == State::Have) };
        if all_there {
            self.from_disk.fetch_add((b - a) as u64, Ordering::Relaxed);
        } else {
            self.present(a, b).map_err(|e| std::io::Error::other(format!("{e:#}")))?;
        }
        #[cfg(unix)]
        std::os::unix::fs::FileExt::read_exact_at(&self.data, &mut buf[..n], offset)?;
        #[cfg(windows)]
        {
            let mut at = 0usize;
            while at < n {
                let k = std::os::windows::fs::FileExt::seek_read(&self.data, &mut buf[at..n], offset + at as u64)?;
                if k == 0 {
                    return Err(std::io::Error::new(std::io::ErrorKind::UnexpectedEof, "store data is short"));
                }
                at += k;
            }
        }
        Ok(n)
    }
    fn len(&self) -> u64 {
        self.len
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read as _;
    use std::sync::Arc;

    /// A one-file range server; counts requests, can stop answering after `budget` of them (a dropped
    /// connection), and corrupts the first answer when `corrupt_once` is set.
    pub(super) fn serve(data: Arc<Vec<u8>>, budget: Arc<AtomicU64>, corrupt_once: bool) -> (String, Arc<AtomicU64>) {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/f", l.local_addr().unwrap());
        let hits = Arc::new(AtomicU64::new(0));
        let h = hits.clone();
        std::thread::spawn(move || {
            let mut corrupt = corrupt_once;
            for c in l.incoming() {
                let Ok(mut c) = c else { return };
                let mut req = Vec::new();
                let mut b = [0u8; 1];
                while !req.ends_with(b"\r\n\r\n") && c.read(&mut b).unwrap_or(0) == 1 {
                    req.push(b[0]);
                }
                let req = String::from_utf8_lossy(&req).to_lowercase();
                let r = req.lines().find_map(|l| l.strip_prefix("range: bytes=")).unwrap().trim().to_string();
                let (a, z) = r.split_once('-').unwrap();
                let (a, z): (usize, usize) = (a.parse().unwrap(), z.parse().unwrap());
                if !(a == 0 && z == 0) {
                    h.fetch_add(1, Ordering::SeqCst);
                    if budget.load(Ordering::SeqCst) == 0 {
                        continue; // drop the connection: the client sees a failure
                    }
                    budget.fetch_sub(1, Ordering::SeqCst);
                }
                let mut body = data[a..=z].to_vec();
                if corrupt && body.len() > 1 {
                    body[0] ^= 1;
                    corrupt = false;
                }
                let head = format!("HTTP/1.1 206 Partial Content\r\ncontent-range: bytes {a}-{z}/{}\r\netag: \"e1\"\r\ncontent-length: {}\r\nconnection: close\r\n\r\n", data.len(), body.len());
                let _ = c.write_all(head.as_bytes());
                let _ = c.write_all(&body);
            }
        });
        (url, hits)
    }

    pub(super) fn sample(n: usize) -> Vec<u8> {
        (0..n).map(|i| (i * 31 % 251) as u8).collect()
    }

    pub(super) fn list(d: &[u8], chunk: usize) -> Vec<(u32, [u8; 32])> {
        d.chunks(chunk).map(|c| (c.len() as u32, Sha256::digest(c).into())).collect()
    }

    pub(super) fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("anathema-store-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn a_plan_is_fetched_once_resumed_after_a_stop_and_not_again() {
        let d = Arc::new(sample(1000 * 64));
        let budget = Arc::new(AtomicU64::new(1));
        let (url, hits) = serve(d.clone(), budget.clone(), false);
        let dir = tmp("resume");
        let plan = [(0u64, 10_000u64), (30_000, 50_000)];
        // a store with 1000 byte blocks; a request joins at most MAX_REQUEST bytes, so here a whole run
        let s = Store::open(&dir, &url, Some(list(&d, 1000))).unwrap();
        // the plan is two runs (blocks 0..10 and 30..50, one request each); the server goes away after the first:
        // the fetch stops with an error, what came is kept
        assert!(s.ensure(&plan, 1, &mut |_, _| {}).is_err());
        let kept = std::fs::read_to_string(dir.join("have")).unwrap().lines().count();
        assert_eq!(kept, 10);
        drop(s);
        // back again: only the missing blocks are asked for
        budget.store(100, Ordering::SeqCst);
        let before = hits.load(Ordering::SeqCst);
        let s = Store::open(&dir, &url, Some(list(&d, 1000))).unwrap();
        s.ensure(&plan, 2, &mut |_, _| {}).unwrap();
        assert_eq!(s.stats().blocks_fetched as usize, 30 - kept);
        assert!(hits.load(Ordering::SeqCst) > before);
        assert_eq!(s.read_vec(29_990, 20).unwrap(), &d[29_990..30_010]);
        drop(s);
        // a re-run with everything there asks for nothing at all
        let before = hits.load(Ordering::SeqCst);
        let s = Store::open_existing(&dir).unwrap();
        s.ensure(&plan, 4, &mut |_, _| {}).unwrap();
        assert_eq!(s.read_vec(0, 10_000).unwrap(), &d[..10_000]);
        assert_eq!(s.read_vec(30_000, 20_000).unwrap(), &d[30_000..50_000]);
        assert_eq!(hits.load(Ordering::SeqCst), before);
        assert_eq!(s.stats().requests, 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Apple's blocks are 10 MB: on a phone's connection the number stood still for minutes, and people took it for stuck.
    #[test]
    fn a_slow_line_shows_that_it_moves_before_a_block_is_whole() {
        let d = sample(3000);
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/f", l.local_addr().unwrap());
        let body = d.clone();
        std::thread::spawn(move || {
            for (n, c) in l.incoming().enumerate() {
                let mut c = c.unwrap();
                let _ = c.read(&mut [0u8; 4096]);
                let (range, body) = if n == 0 { ("0-0", &body[..1]) } else { ("0-2999", &body[..]) };
                let _ = c.write_all(format!("HTTP/1.1 206 Partial Content\r\ncontent-range: bytes {range}/3000\r\netag: \"e1\"\r\ncontent-length: {}\r\nconnection: close\r\n\r\n", body.len()).as_bytes());
                for p in body.chunks(1000) {
                    let _ = c.write_all(p);
                    std::thread::sleep(Duration::from_millis(50));
                }
            }
        });
        let dir = tmp("slow");
        let s = Store::open(&dir, &url, Some(list(&d, 3000))).unwrap();
        let mut told = vec![];
        s.ensure(&[(0, 3000)], 1, &mut |n, of| told.push((n, of))).unwrap();
        assert_eq!((told[0], *told.last().unwrap()), ((0, 3000), (3000, 3000)));
        assert!(told.iter().any(|t| t.0 > 0 && t.0 < 3000), "{told:?}");
        assert!(told.windows(2).all(|w| w[0].0 <= w[1].0), "{told:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A number that jumps back and forth has no speed and no time left: the installer starts measuring afresh each time.
    #[test]
    fn what_is_told_never_goes_back_while_blocks_end_on_several_connections() {
        let d = Arc::new(sample(60 << 20));
        let (url, _) = serve(d.clone(), Arc::new(AtomicU64::new(1000)), false);
        let dir = tmp("steady");
        let s = Store::open(&dir, &url, Some(list(&d, 10 << 20))).unwrap();
        let mut told = vec![];
        s.ensure(&[(0, d.len() as u64)], 4, &mut |n, _| told.push(n)).unwrap();
        assert!(told.windows(2).all(|w| w[0] <= w[1]), "{told:?}");
        assert!(told.len() > 12 && *told.last().unwrap() == d.len() as u64, "{told:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_damaged_answer_is_fetched_again_and_never_kept() {
        let d = Arc::new(sample(8000));
        let (url, _) = serve(d.clone(), Arc::new(AtomicU64::new(100)), true);
        let dir = tmp("damaged");
        let s = Store::open(&dir, &url, Some(list(&d, 1000))).unwrap();
        assert_eq!(s.read_vec(0, 8000).unwrap(), *d);
        assert_eq!(s.stats().bytes, 16_000, "the damaged run was asked for twice");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn another_file_starts_the_store_over() {
        let d = Arc::new(sample(5000));
        let (url, _) = serve(d.clone(), Arc::new(AtomicU64::new(100)), false);
        let dir = tmp("other");
        let s = Store::open(&dir, &url, Some(list(&d, 1000))).unwrap();
        s.ensure(&[(0, 5000)], 1, &mut |_, _| {}).unwrap();
        drop(s);
        // same file, a chunk list that says otherwise (another version): nothing is reused
        let mut other = list(&d, 1000);
        other[0].1[0] ^= 1;
        let s = Store::open(&dir, &url, Some(other)).unwrap();
        assert!(!s.has(&[(1000, 5000)]));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn blocks_put_in_are_kept_when_the_server_is_asked_later() {
        let d = Arc::new(sample(3000));
        let (url, hits) = serve(d.clone(), Arc::new(AtomicU64::new(100)), false);
        let dir = tmp("put");
        let s = Store::open_offline(&dir, &url, 3000, Some(list(&d, 1000))).unwrap();
        assert!(s.put(0, &d[1000..2000]).is_err(), "not the bytes of that block");
        assert!(s.put(500, &d[500..1500]).is_err(), "not a block");
        s.put(0, &d[..1000]).unwrap();
        s.put(2000, &d[2000..]).unwrap();
        assert_eq!((s.block_span(1), s.missing_bytes(&[0, 1, 2])), ((1000, 1000), 1000));
        drop(s);
        assert_eq!(hits.load(Ordering::SeqCst), 0);
        // the server has an ETag the store never saw: the blocks stay, only the missing one is asked for
        let s = Store::open(&dir, &url, Some(list(&d, 1000))).unwrap();
        s.ensure(&[(0, 3000)], 1, &mut |_, _| {}).unwrap();
        assert_eq!((s.stats().bytes, s.read_vec(0, 3000).unwrap()), (1000, d.to_vec()));
        drop(s);
        // and a store that has the server's ETag keeps it when it is opened without the server
        assert_eq!(Store::open_offline(&dir, &url, 3000, Some(list(&d, 1000))).unwrap().etag(), Some("\"e1\""));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn chunk_lists_are_checked() {
        let d = sample(2500);
        let mut raw = b"CNKL".to_vec();
        raw.extend([36, 0, 0, 0, 1, 1, 2, 0]);
        let l = list(&d, 1000);
        for n in [l.len() as u64, 36, 36] {
            raw.extend(n.to_le_bytes());
        }
        for (n, h) in &l {
            raw.extend(n.to_le_bytes());
            raw.extend(h);
        }
        assert_eq!(chunklist(&raw, 2500).unwrap().len(), 3);
        assert!(chunklist(&raw, 2501).is_err());
        assert!(chunklist(&raw[..40], 2500).is_err());
    }
}
