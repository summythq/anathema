//! `fetch --media`: the optional copy of macOS on the installer's USB drive (see `anathema_mediapack`). It holds the
//! blocks of the download stores that an installation reads; they are copied into the cache, each checked, and what
//! cannot be read or is wrong comes from the network as usual.

use crate::{ev, fail, fetch, Args};
use anathema_media::blockstore::{self, Store};
use anathema_media::kdk::{extract::MARKER, pin::KDK_27};
use anathema_media::{http, readat::ReadAt};
use anathema_mediapack::{gpt, At, Block, Manifest, Pack};
use anyhow::{ensure, Context, Result};
use serde_json::json;
use std::fs::File;
use std::io;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

/// The names of the manifest's files. The chunk list of the package is one of them: the package's store cannot be
/// laid out without it.
pub(crate) const LIST_NAME: &str = "InstallAssistant.pkg.integrityDataV1";
#[allow(non_snake_case)]
pub(crate) fn KDK_NAME() -> &'static str {
    KDK_27.url.rsplit('/').next().unwrap_or("")
}

/// Where a pack starts in a file or on a drive.
struct Place(File, u64);

impl At for Place {
    fn read_at(&self, off: u64, buf: &mut [u8]) -> io::Result<()> {
        At::read_at(&self.0, self.1 + off, buf)
    }
}

pub(crate) struct Media {
    pack: Pack<Place>,
    /// the same bytes, to read without checking: reading and hashing then run side by side
    raw: Place,
    from_network: AtomicU64,
}

impl Media {
    /// The pack at `path` for the manifest this program was built with.
    pub fn embedded(path: &Path) -> io::Result<Media> {
        let m = Manifest::embedded().ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "this program was built without a list of what such a copy holds"))?;
        if m.build != fetch::BUILD {
            return Err(io::Error::new(io::ErrorKind::NotFound, format!("this program's list is for build {}, not {}", m.build, fetch::BUILD)));
        }
        Self::open(path, m)
    }

    /// `path`: a pack at the start (a file or the pack's partition), or a whole drive with the pack's partition.
    pub fn open(path: &Path, manifest: Manifest) -> io::Result<Media> {
        let file = File::open(path)?;
        let at = |start: u64| -> io::Result<Media> {
            let pack = Pack::open(Place(file.try_clone()?, start), manifest.clone())?;
            Ok(Media { pack, raw: Place(file.try_clone()?, start), from_network: AtomicU64::new(0) })
        };
        at(0).or_else(|e| {
            let mut front = vec![0u8; gpt::FRONT];
            match At::read_at(&file, 0, &mut front).ok().and_then(|()| gpt::find_pack(&front)) {
                Some((start, len)) if len >= manifest.pack_len => at(start),
                _ => Err(e),
            }
        })
    }

    fn manifest(&self) -> &Manifest {
        self.pack.manifest()
    }

    /// The block from the drive, or from the network when the drive's is no good.
    fn block(&self, b: &Block) -> Result<Vec<u8>> {
        let bad = match self.pack.read(b) {
            Ok(d) => return Ok(d),
            Err(e) => e,
        };
        ev::warn(format!("the copy on the USB drive: {bad}; getting that part from the network"));
        let url = &self.manifest().files[b.file].url;
        let fetched = http::client().and_then(|c| {
            http::probe(&c, url)?;
            http::fetch_range(&c, url, b.offset, b.offset + b.len as u64 - 1, None)
        });
        match fetched {
            Ok(d) if b.is_right(&d) => {
                self.from_network.fetch_add(b.len as u64, Ordering::Relaxed);
                Ok(d)
            }
            Ok(_) => no_copy(&format!("{bad}, and the server sent something else")),
            Err(e) => no_copy(&format!("{bad}, and it could not be downloaded ({e:#})")),
        }
    }
}

/// Neither the drive nor the network has it.
fn no_copy<T>(why: &str) -> Result<T> {
    fail(
        "media",
        format!("Part of the copy of macOS on the USB drive cannot be used and there is no network to get it from: {why}"),
        "connect this PC to the internet (an Ethernet cable or a phone's USB tethering) and try again, or write the USB drive again",
    )
}

/// One file of the manifest, read from the pack's blocks. A read outside them is an error.
struct PackFile {
    media: Arc<Media>,
    file: usize,
    last: Mutex<Option<(u64, Vec<u8>)>>,
    /// the error of a failed block, kept: it has the code and hint, which an io::Error loses
    failed: Arc<Mutex<Option<anyhow::Error>>>,
}

impl ReadAt for PackFile {
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
        if offset >= self.len() || buf.is_empty() {
            return Ok(0);
        }
        let m = self.media.manifest();
        let b = m.blocks_of(self.file).find(|b| b.offset <= offset && offset < b.offset + b.len as u64).ok_or_else(|| io::Error::other(format!("the copy on the drive does not hold byte {offset} of {}", m.files[self.file].name)))?;
        let mut last = self.last.lock().unwrap();
        if last.as_ref().is_none_or(|(at, _)| *at != b.offset) {
            match self.media.block(b) {
                Ok(d) => *last = Some((b.offset, d)),
                Err(e) => {
                    let text = e.to_string();
                    *self.failed.lock().unwrap() = Some(e);
                    return Err(io::Error::other(text));
                }
            }
        }
        let d = &last.as_ref().expect("just filled").1[(offset - b.offset) as usize..];
        let n = buf.len().min(d.len());
        buf[..n].copy_from_slice(&d[..n]);
        Ok(n)
    }
    fn len(&self) -> u64 {
        self.media.manifest().files[self.file].size
    }
}

/// A download store to fill, and the manifest's file whose blocks go into it.
struct Fill {
    dir: std::path::PathBuf,
    file: usize,
    chunks: Option<Vec<(u32, [u8; 32])>>,
    store: Store,
}

impl Fill {
    fn open(media: &Media, file: usize, dir: std::path::PathBuf, chunks: Option<Vec<(u32, [u8; 32])>>) -> Result<Fill> {
        let s = &media.manifest().files[file];
        ensure!(blockstore::layout_id(chunks.as_deref()) == s.layout, "the manifest's blocks of {} are not laid out as this program's store", s.name);
        let store = Store::open_offline(&dir, &s.url, s.size, chunks.clone())?;
        Ok(Fill { dir, file, chunks, store })
    }

    fn missing(&self, b: &Block) -> bool {
        !self.store.has(&[(b.offset, b.offset + b.len as u64)])
    }
}

/// Copies every missing block of the stores from the drive: one thread reads, this one checks and writes. Blocks that
/// cannot be read or are wrong are left out. Returns the bytes taken.
fn copy(media: &Media, fills: &[Fill], done: &mut u64, total: u64, prog: &mut ev::Progress) -> Result<u64> {
    let manifest = media.manifest();
    let wanted: Vec<(&Fill, &Block)> = fills.iter().flat_map(|f| manifest.blocks_of(f.file).filter(|b| f.missing(b)).map(move |b| (f, b))).collect();
    let mut taken = 0;
    std::thread::scope(|s| -> Result<()> {
        let (tx, rx) = std::sync::mpsc::sync_channel(2);
        s.spawn(move || {
            for (f, b) in wanted {
                let mut data = vec![0u8; b.len as usize];
                let r = media.raw.read_at(b.at, &mut data).map(|()| data);
                if tx.send((f, b, r)).is_err() {
                    return;
                }
            }
        });
        for (f, b, r) in rx {
            match r {
                Ok(d) if b.is_right(&d) => {
                    f.store.put(b.offset, &d).with_context(|| format!("writing {}", f.dir.display()))?;
                    taken += b.len as u64;
                    *done += b.len as u64;
                    prog.at(*done, total);
                }
                Ok(_) => ev::warn(format!("the block at {} of {} on the USB drive is damaged", b.offset, manifest.files[b.file].name)),
                Err(e) => ev::warn(format!("the block at {} of {} on the USB drive cannot be read: {e}", b.offset, manifest.files[b.file].name)),
            }
        }
        Ok(())
    })?;
    Ok(taken)
}

/// `fetch` with a finished pack. The same events as a download, and no network unless the drive's copy has a fault.
pub(crate) fn run(a: &Args, cache: &Path, media: Arc<Media>) -> Result<i32> {
    let m = media.manifest().clone();
    let file = |name: &str| m.file(name).with_context(|| format!("the manifest has no {name}"));
    let pkg = file(fetch::PKG_NAME)?;
    let size = m.files[pkg].size;
    ev::step("catalog", "Finding macOS 27.3 on the installer's USB drive");
    ev::log(format!("Apple product {}: {size} bytes", m.product));
    let failed = Arc::new(Mutex::new(None));
    let reader = Arc::new(PackFile { media: media.clone(), file: pkg, last: Mutex::default(), failed: failed.clone() });
    match fetch::license_step(a, cache, &m.product, reader) {
        Ok(Some(code)) => return Ok(code),
        Ok(None) => {}
        Err(e) => return Err(failed.lock().unwrap().take().unwrap_or(e)),
    }

    ev::step("download", "Copying macOS 27.3 from the installer's USB drive");
    let mut fills = Vec::new();
    if !fetch::complete(cache, size) {
        let list = file(LIST_NAME)?;
        let mut blocks = m.blocks_of(list);
        let (b, None) = (blocks.next().context("the manifest has no chunk list")?, blocks.next()) else { anyhow::bail!("the manifest's chunk list is more than one block") };
        let chunks = blockstore::chunklist(&media.block(b)?, size)?;
        fills.push(Fill::open(&media, pkg, cache.join(fetch::STORE_NAME), Some(chunks))?);
    }
    // the KDK: unless an earlier build already unpacked it
    let tree = cache.join("kdk").join(KDK_27.build);
    let unpacked = tree.join(MARKER).exists() && std::fs::read_to_string(tree.join(".anathema-pin")).is_ok_and(|s| s.trim() == KDK_27.sha256);
    if !unpacked {
        fills.push(Fill::open(&media, file(KDK_NAME())?, cache.join("kdk").join(format!("{}.store", KDK_27.build)), None)?);
    }

    let blocks = || fills.iter().flat_map(|f| m.blocks_of(f.file).map(move |b| (f, b)));
    let total: u64 = blocks().map(|(_, b)| b.len as u64).sum();
    let need: u64 = blocks().filter(|(f, b)| f.missing(b)).map(|(_, b)| b.len as u64).sum();
    if fetch::free_space(cache).is_some_and(|free| free < need) {
        return fail("space", format!("{} has too little free space", cache.display()), format!("free {} GB", need / 1_000_000_000 + 1));
    }
    let mut done = total - need;
    let mut prog = ev::Progress::new("bytes");
    let from_drive = copy(&media, &fills, &mut done, total, &mut prog)?;

    // what the drive did not give comes from the server
    let mut from_network = media.from_network.load(Ordering::Relaxed);
    for f in fills {
        let ranges: Vec<(u64, u64)> = m.blocks_of(f.file).map(|b| (b.offset, b.offset + b.len as u64)).collect();
        if f.store.has(&ranges) {
            continue;
        }
        let source = &m.files[f.file];
        ev::log(format!("downloading the parts of {} that the USB drive could not give", source.name));
        drop(f.store);
        let online = Store::open(&f.dir, &source.url, f.chunks).and_then(|store| {
            ensure!(store.len() == source.size, "the server's {} is not the one this program knows", source.name);
            let blocks = store.blocks_for(&ranges);
            let had = store.block_bytes(&blocks) - store.missing_bytes(&blocks);
            store.ensure(&ranges, fetch::FETCH_CONNECTIONS, &mut |a, _| prog.at(done + a.saturating_sub(had), total))?;
            done += store.block_bytes(&blocks) - had;
            Ok(store.stats().bytes)
        });
        match online {
            Ok(n) => from_network += n,
            Err(e) => return no_copy(&format!("{e:#}")),
        }
    }
    prog.at(total, total);
    ev::log(format!("{:.2} GB copied from the USB drive, {:.2} GB downloaded", from_drive as f64 / 1e9, from_network as f64 / 1e9));
    // bytes, for scripts and tests that look for them
    ev::log(format!("bytes from the drive {from_drive}, from the network {from_network}"));
    let path = if fetch::complete(cache, size) { cache.join(fetch::PKG_NAME) } else { cache.join(fetch::STORE_NAME) };
    ev::emit(json!({"event": "fetched", "path": path.display().to_string(), "build": fetch::BUILD}));
    Ok(0)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use anathema_mediapack::{hex, FIRST, HEAD};
    use sha2::{Digest, Sha256};
    use std::io::{Read, Write};
    use std::path::PathBuf;

    const LICENSE_HTML: &str = "<html><head><title>x</title></head><body><h1>APPLE SOFTWARE</h1><p>Terms &amp; conditions.</p></body></html>";
    const PKG_CHUNK: usize = 1000;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("anathema-media-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn cpio_entry(name: &str, data: &[u8]) -> Vec<u8> {
        let mut e = format!("070707{:06o}{:06o}{:06o}{:06o}{:06o}{:06o}{:06o}{:011o}{:06o}{:011o}", 0, 1, 0o100644, 0, 0, 1, 0, 0, name.len() + 1, data.len()).into_bytes();
        e.extend(name.as_bytes());
        e.push(0);
        e.extend(data);
        e
    }

    /// A package as the license step reads it (a xar with a pbzx `Payload`), followed by bytes it does not read.
    fn package() -> Vec<u8> {
        let mut cpio = cpio_entry("./Applications/Install.app/Contents/Resources/en.lproj/License.html", LICENSE_HTML.as_bytes());
        cpio.extend(cpio_entry("TRAILER!!!", b""));
        let mut payload = b"pbzx".to_vec();
        payload.extend((1u64 << 24).to_be_bytes());
        payload.extend((cpio.len() as u64).to_be_bytes());
        payload.extend((cpio.len() as u64).to_be_bytes());
        payload.extend(cpio);
        let toc = format!("<?xml version=\"1.0\"?><xar><toc><file id=\"1\"><data><offset>0</offset><length>{}</length><encoding style=\"application/octet-stream\"/></data><name>Payload</name><type>file</type></file></toc></xar>", payload.len());
        let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        z.write_all(toc.as_bytes()).unwrap();
        let z = z.finish().unwrap();
        let mut pkg = b"xar!".to_vec();
        pkg.extend(28u16.to_be_bytes());
        pkg.extend(1u16.to_be_bytes());
        pkg.extend((z.len() as u64).to_be_bytes());
        pkg.extend((toc.len() as u64).to_be_bytes());
        pkg.extend(1u32.to_be_bytes());
        pkg.extend(z);
        pkg.extend(payload);
        let n = pkg.len().div_ceil(PKG_CHUNK) * PKG_CHUNK + 3 * PKG_CHUNK;
        pkg.resize(n, 7);
        pkg
    }

    struct Server {
        url: String,
        /// requests for bytes of files, the size probes included
        hits: Arc<AtomicU64>,
    }

    fn serve(files: Vec<(&'static str, Vec<u8>)>) -> Server {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", l.local_addr().unwrap());
        let hits = Arc::new(AtomicU64::new(0));
        let h = hits.clone();
        std::thread::spawn(move || {
            for c in l.incoming() {
                let Ok(mut c) = c else { return };
                let mut req = Vec::new();
                let mut b = [0u8; 1];
                while !req.ends_with(b"\r\n\r\n") && c.read(&mut b).unwrap_or(0) == 1 {
                    req.push(b[0]);
                }
                h.fetch_add(1, Ordering::SeqCst);
                let req = String::from_utf8_lossy(&req).to_string();
                let path = req.split_whitespace().nth(1).unwrap_or("/");
                let Some((_, data)) = files.iter().find(|(n, _)| path == format!("/{n}")) else { continue };
                let lower = req.to_lowercase();
                let r = lower.lines().find_map(|l| l.strip_prefix("range: bytes=")).unwrap_or("0-0").trim().to_string();
                let (a, z) = r.split_once('-').unwrap();
                let (a, z): (usize, usize) = (a.parse().unwrap(), z.parse().unwrap());
                let body = &data[a..=z.min(data.len() - 1)];
                let head = format!("HTTP/1.1 206 Partial Content\r\ncontent-range: bytes {a}-{}/{}\r\netag: \"e1\"\r\ncontent-length: {}\r\nconnection: close\r\n\r\n", a + body.len() - 1, data.len(), body.len());
                let _ = c.write_all(head.as_bytes());
                let _ = c.write_all(body);
            }
        });
        Server { url, hits }
    }

    /// Nothing listens there.
    const OFFLINE: &str = "http://127.0.0.1:1";

    struct World {
        pkg: Vec<u8>,
        list: Vec<u8>,
        chunks: Vec<(u32, [u8; 32])>,
        kdk: Vec<u8>,
        server: Server,
        /// the manifest names the server, or nowhere
        manifest: Manifest,
        pack: Vec<u8>,
    }

    /// Made-up files, a manifest of the package's blocks but the last, and a finished pack of them.
    fn world(online: bool) -> World {
        let pkg = package();
        let chunks: Vec<(u32, [u8; 32])> = pkg.chunks(PKG_CHUNK).map(|c| (c.len() as u32, Sha256::digest(c).into())).collect();
        let mut list = b"CNKL".to_vec();
        list.extend([36, 0, 0, 0, 1, 1, 2, 0]);
        for n in [chunks.len() as u64, 36, 36] {
            list.extend(n.to_le_bytes());
        }
        for (n, h) in &chunks {
            list.extend(n.to_le_bytes());
            list.extend(h);
        }
        let kdk: Vec<u8> = (0..6000u32).map(|i| (i % 241) as u8).collect();
        let server = serve(vec![("list", list.clone()), ("pkg", pkg.clone()), ("kdk", kdk.clone())]);
        let base = if online { server.url.clone() } else { OFFLINE.to_string() };
        let sha = |d: &[u8]| hex(&Sha256::digest(d));
        let mut text = format!("build {}\nproduct 000-1\nfile {} plain 4194304 {LIST_NAME} {base}/list\nblock 0 {} {}\n", fetch::BUILD, list.len(), list.len(), sha(&list));
        text += &format!("file {} {} {} {base}/pkg\n", pkg.len(), blockstore::layout_id(Some(&chunks)), fetch::PKG_NAME);
        for (i, c) in pkg.chunks(PKG_CHUNK).enumerate().take(chunks.len() - 1) {
            text += &format!("block {} {} {}\n", i * PKG_CHUNK, c.len(), sha(c));
        }
        text += &format!("file {} {} {} {base}/kdk\nblock 0 {} {}\n", kdk.len(), blockstore::layout_id(None), KDK_NAME(), kdk.len(), sha(&kdk));
        let manifest = Manifest::parse(&text).unwrap();
        let mut pack = vec![0u8; manifest.pack_len as usize];
        for b in &manifest.blocks {
            let from = [&list, &pkg, &kdk][b.file];
            pack[b.at as usize..][..b.len as usize].copy_from_slice(&from[b.offset as usize..][..b.len as usize]);
        }
        pack[..HEAD].copy_from_slice(&manifest.head());
        World { pkg, list, chunks, kdk, server, manifest, pack }
    }

    impl World {
        fn open(&self, dir: &Path, bytes: &[u8]) -> io::Result<Media> {
            let p = dir.join("pack");
            std::fs::write(&p, bytes).unwrap();
            Media::open(&p, self.manifest.clone())
        }

        fn fetch(&self, dir: &Path, pack: &[u8], flags: &[&str]) -> Result<i32> {
            let argv: Vec<String> = flags.iter().map(|s| s.to_string()).collect();
            let a = Args::parse(&argv, &["accept-license"]).unwrap();
            let cache = dir.join("cache");
            std::fs::create_dir_all(&cache).unwrap();
            run(&a, &cache, Arc::new(self.open(dir, pack).unwrap()))
        }

        fn hits(&self) -> u64 {
            self.server.hits.load(Ordering::SeqCst)
        }

        /// A byte of the pack's copy of block `offset` of file `name`, flipped.
        fn damaged(&self, name: &str, offset: u64) -> Vec<u8> {
            let file = self.manifest.file(name).unwrap();
            let b = self.manifest.blocks_of(file).find(|b| b.offset == offset).unwrap();
            let mut p = self.pack.clone();
            p[b.at as usize] ^= 1;
            p
        }

        /// Both stores hold every block of the manifest, with the right bytes.
        fn assert_complete(&self, dir: &Path) {
            let cache = dir.join("cache");
            let pkg = Store::open_existing(&cache.join(fetch::STORE_NAME)).unwrap();
            let end = (self.chunks.len() - 1) * PKG_CHUNK;
            assert!(pkg.has(&[(0, end as u64)]));
            assert_eq!(pkg.read_vec(0, end).unwrap(), &self.pkg[..end]);
            let kdk = Store::open_existing(&cache.join("kdk").join(format!("{}.store", KDK_27.build))).unwrap();
            assert!(kdk.has(&[(0, self.kdk.len() as u64)]));
            assert_eq!(kdk.read_vec(0, self.kdk.len()).unwrap(), self.kdk);
        }
    }

    #[test]
    fn a_complete_pack_needs_no_network() {
        let w = world(true);
        let d = tmp("complete");
        assert_eq!(w.fetch(&d, &w.pack, &["--accept-license"]).unwrap(), 0);
        assert_eq!(w.hits(), 0);
        w.assert_complete(&d);
        assert!(std::fs::read_to_string(d.join("cache/license.txt")).unwrap().contains("Terms & conditions."));
        assert!(std::fs::read_to_string(d.join("cache/license-accepted.txt")).unwrap().contains("product 000-1\n"));
        // again: the stores are left alone, and nothing is asked for
        let have = d.join("cache").join(fetch::STORE_NAME).join("have");
        let before = std::fs::read_to_string(&have).unwrap();
        assert_eq!(w.fetch(&d, &w.pack, &["--accept-license"]).unwrap(), 0);
        assert_eq!((std::fs::read_to_string(&have).unwrap(), w.hits()), (before, 0));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn the_license_from_the_drive_is_the_one_from_apple() {
        let w = world(true);
        let d = tmp("license");
        let online: Arc<dyn ReadAt + Send + Sync> = Arc::new(http::Remote::open(http::client().unwrap(), &format!("{}/pkg", w.server.url)).unwrap());
        let online = fetch::license_text(online).unwrap();
        let before = w.hits();
        let media = Arc::new(w.open(&d, &w.pack).unwrap());
        let offline = fetch::license_text(Arc::new(PackFile { media, file: 1, last: Mutex::default(), failed: Arc::default() })).unwrap();
        assert_eq!(offline, online);
        assert_eq!(w.hits(), before);
        // shown, not accepted: exit code 3 and nothing else happens
        assert_eq!(w.fetch(&d, &w.pack, &[]).unwrap(), 3);
        assert!(!d.join("cache").join(fetch::STORE_NAME).exists() && !d.join("cache/license.txt").exists());
        assert_eq!(w.hits(), before);
        // another digest than the one that was shown is refused
        let e = w.fetch(&d, &w.pack, &["--accept-license", "--license-sha256", "00"]).unwrap_err();
        assert_eq!(e.downcast_ref::<crate::Fail>().unwrap().code, "license");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_damaged_block_comes_from_the_network() {
        let w = world(true);
        let d = tmp("damaged");
        // one of the package's (past what the license reads) and the KDK's
        let mut pack = w.damaged(fetch::PKG_NAME, ((w.chunks.len() - 2) * PKG_CHUNK) as u64);
        let kdk = w.manifest.blocks.last().unwrap().at as usize;
        pack[kdk] ^= 1;
        assert_eq!(w.fetch(&d, &pack, &["--accept-license"]).unwrap(), 0);
        assert!(w.hits() > 0);
        w.assert_complete(&d);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_damaged_license_block_comes_from_the_network() {
        let w = world(true);
        let d = tmp("damaged-license");
        assert_eq!(w.fetch(&d, &w.damaged(fetch::PKG_NAME, 0), &["--accept-license"]).unwrap(), 0);
        w.assert_complete(&d);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_damaged_block_and_no_network_is_said_so() {
        let w = world(false);
        let d = tmp("offline");
        for offset in [0, (w.chunks.len() - 2) * PKG_CHUNK] {
            let e = w.fetch(&d, &w.damaged(fetch::PKG_NAME, offset as u64), &["--accept-license"]).unwrap_err();
            let f = e.downcast_ref::<crate::Fail>().unwrap_or_else(|| panic!("{e:#}"));
            assert_eq!(f.code, "media");
            assert!(f.hint.contains("connect this PC to the internet"), "{}", f.hint);
        }
        // what was good is kept: with a good drive nothing more is needed
        assert_eq!(w.fetch(&d, &w.pack, &["--accept-license"]).unwrap(), 0);
        w.assert_complete(&d);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_damaged_chunk_list_comes_from_the_network() {
        let w = world(true);
        let d = tmp("list");
        assert!(!w.list.is_empty());
        assert_eq!(w.fetch(&d, &w.damaged(LIST_NAME, 0), &["--accept-license"]).unwrap(), 0);
        w.assert_complete(&d);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_store_that_is_there_is_added_to_not_started_over() {
        let w = world(true);
        let d = tmp("existing");
        let dir = d.join("cache").join(fetch::STORE_NAME);
        // as an earlier download left it: two blocks, with the server's ETag
        let s = Store::open(&dir, &format!("{}/pkg", w.server.url), Some(w.chunks.clone())).unwrap();
        s.ensure(&[(0, 2 * PKG_CHUNK as u64)], 1, &mut |_, _| {}).unwrap();
        drop(s);
        let before = w.hits();
        // the drive's copies of those two are bad: they are not looked at
        let mut pack = w.damaged(fetch::PKG_NAME, PKG_CHUNK as u64);
        let second = w.manifest.blocks_of(1).nth(1).unwrap().at as usize;
        pack[second] = w.pkg[PKG_CHUNK];
        let first = w.manifest.blocks_of(1).next().unwrap().at as usize;
        pack[first] ^= 1;
        let media = Arc::new(w.open(&d, &pack).unwrap());
        let a = Args::parse(&["--accept-license".into()], &["accept-license"]).unwrap();
        // (the license step reads the drive, so its damaged block 0 is taken from the server once)
        assert_eq!(run(&a, &d.join("cache"), media).unwrap(), 0);
        assert_eq!(w.hits(), before + 2, "a probe and block 0 for the license");
        w.assert_complete(&d);
        assert!(std::fs::read_to_string(dir.join("meta")).unwrap().contains("etag \"e1\""));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn only_a_finished_pack_for_this_manifest_opens() {
        let w = world(false);
        let d = tmp("open");
        assert!(w.open(&d, &w.pack).is_ok());
        let mut unfinished = w.pack.clone();
        unfinished[..HEAD].fill(0);
        assert!(w.open(&d, &unfinished).is_err());
        let other = world(true).manifest;
        assert!(Media::open(&d.join("pack"), other).is_err());
        assert!(Media::open(&d.join("nothing"), w.manifest.clone()).is_err());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_whole_drive_is_looked_through_for_the_partition() {
        let w = world(false);
        let d = tmp("drive");
        let start = 3 * FIRST;
        let mut drive = vec![0u8; start as usize];
        drive[512..520].copy_from_slice(b"EFI PART");
        let e = 1024 + 128;
        drive[e..e + 16].copy_from_slice(&gpt::TYPE);
        drive[e + 32..e + 40].copy_from_slice(&(start / 512).to_le_bytes());
        drive[e + 40..e + 48].copy_from_slice(&((start + w.manifest.pack_len) / 512 - 1).to_le_bytes());
        drive.extend(&w.pack);
        let media = w.open(&d, &drive).unwrap();
        assert_eq!(media.block(&w.manifest.blocks[1]).unwrap(), &w.pkg[..PKG_CHUNK]);
        assert_eq!(w.fetch(&d, &drive, &["--accept-license"]).unwrap(), 0);
        w.assert_complete(&d);
        let _ = std::fs::remove_dir_all(&d);
    }
}
