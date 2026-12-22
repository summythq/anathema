use anathema_media::aa;
use anathema_media::apfs;
use anathema_media::kdk::hfs::Hfs;
use anathema_media::kdk::udif::Udif;
use anathema_media::readat::{FileAt, ReadAt};
use anathema_media::zip::Zip;
use anyhow::{anyhow, bail, Context, Result};
use std::collections::{BTreeMap, VecDeque};
use std::fs::{self, File};
use std::io::{self, BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{mpsc, Arc};
use std::time::Instant;

extern "C" {
    fn lzraven_decode_buffer_ex(
        dst: *mut u8,
        dst_capacity: usize,
        src: *const u8,
        src_size: usize,
        status: *mut i32,
    ) -> usize;
}

fn lzraven_decode(src: &[u8], unc_size: usize) -> Result<Vec<u8>> {
    let mut dst = vec![0u8; unc_size];
    let mut status: i32 = 0;
    let n = unsafe {
        lzraven_decode_buffer_ex(
            dst.as_mut_ptr(),
            dst.len(),
            src.as_ptr(),
            src.len(),
            &mut status,
        )
    };
    if status != 0 {
        bail!("lzraven_decode failed with status={status} (wrote {n}/{unc_size})");
    }
    dst.truncate(n);
    Ok(dst)
}

fn decode_pbzm_chunk(cbuf: Vec<u8>, unc: usize) -> Result<Vec<u8>> {
    if cbuf.len() == unc && !cbuf.starts_with(&[0x2b, 0x00, 0xca, 0xec]) {
        Ok(cbuf)
    } else if cbuf.starts_with(&[0x2b, 0x00, 0xca, 0xec]) {
        let dec = lzraven_decode(&cbuf, unc)?;
        if dec.len() != unc {
            bail!("lzraven decoded {} bytes, header said {unc}", dec.len());
        }
        Ok(dec)
    } else if cbuf.len() == unc {
        Ok(cbuf)
    } else {
        bail!(
            "unknown pbzm block codec: magic={:02x?} comp={} unc={unc}",
            &cbuf[..cbuf.len().min(8)],
            cbuf.len()
        );
    }
}

/// Multi-threaded streaming pbzm decoder.
struct ParPbzm {
    rx: mpsc::Receiver<Result<Vec<u8>>>,
    buf: Vec<u8>,
    pos: usize,
    eof: bool,
    _handle: Option<std::thread::JoinHandle<()>>,
    pub consumed: Arc<AtomicU64>,
}

impl ParPbzm {
    fn new(mut r: Box<dyn Read + Send>, threads: usize) -> Result<Self> {
        let mut hdr = [0u8; 12];
        r.read_exact(&mut hdr).context("reading pbzm header")?;
        if &hdr[..4] != b"pbzm" {
            bail!("not a pbzm stream (magic={:?})", &hdr[..4]);
        }
        let consumed = Arc::new(AtomicU64::new(12));
        let consumed_bg = consumed.clone();
        let (out_tx, out_rx) = mpsc::sync_channel::<Result<Vec<u8>>>(threads * 2);

        let handle = std::thread::spawn(move || {
            let mut in_flight: VecDeque<std::thread::JoinHandle<Result<Vec<u8>>>> = VecDeque::new();
            let flush_one = |q: &mut VecDeque<std::thread::JoinHandle<Result<Vec<u8>>>>| -> bool {
                if let Some(h) = q.pop_front() {
                    let res = match h.join() {
                        Ok(r) => r,
                        Err(_) => Err(anyhow!("pbzm worker panicked")),
                    };
                    if out_tx.send(res).is_err() {
                        return false;
                    }
                }
                true
            };

            loop {
                let mut bh = [0u8; 16];
                let mut got = 0;
                while got < 16 {
                    match r.read(&mut bh[got..]) {
                        Ok(0) => break,
                        Ok(k) => got += k,
                        Err(e) => {
                            let _ = out_tx.send(Err(anyhow!("pbzm read error: {e}")));
                            return;
                        }
                    }
                }
                if got == 0 {
                    break;
                }
                if got < 16 {
                    let _ = out_tx.send(Err(anyhow!("truncated pbzm block header ({got}/16)")));
                    return;
                }
                let unc = u64::from_be_bytes(bh[0..8].try_into().unwrap()) as usize;
                let comp = u64::from_be_bytes(bh[8..16].try_into().unwrap()) as usize;
                if unc > (1 << 30) || comp > (1 << 30) {
                    let _ = out_tx.send(Err(anyhow!("insane pbzm block sizes unc={unc} comp={comp}")));
                    return;
                }
                let mut cbuf = vec![0u8; comp];
                if let Err(e) = r.read_exact(&mut cbuf) {
                    let _ = out_tx.send(Err(anyhow!("pbzm payload read error: {e}")));
                    return;
                }
                consumed_bg.fetch_add(16 + comp as u64, Ordering::Relaxed);
                in_flight.push_back(std::thread::spawn(move || decode_pbzm_chunk(cbuf, unc)));
                if in_flight.len() >= threads && !flush_one(&mut in_flight) {
                    return;
                }
            }
            while !in_flight.is_empty() {
                if !flush_one(&mut in_flight) {
                    return;
                }
            }
        });

        Ok(Self {
            rx: out_rx,
            buf: Vec::new(),
            pos: 0,
            eof: false,
            _handle: Some(handle),
            consumed,
        })
    }
}

impl Drop for ParPbzm {
    fn drop(&mut self) {
        // Drop receiver first so producer exits if still blocked on send.
        if let Some(h) = self._handle.take() {
            let _ = h.join();
        }
    }
}

impl Read for ParPbzm {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        while self.pos >= self.buf.len() {
            if self.eof {
                return Ok(0);
            }
            match self.rx.recv() {
                Ok(Ok(v)) => {
                    self.buf = v;
                    self.pos = 0;
                }
                Ok(Err(e)) => {
                    self.eof = true;
                    return Err(io::Error::new(io::ErrorKind::InvalidData, format!("{e:#}")));
                }
                Err(_) => {
                    self.eof = true;
                    return Ok(0);
                }
            }
        }
        let n = out.len().min(self.buf.len() - self.pos);
        out[..n].copy_from_slice(&self.buf[self.pos..self.pos + n]);
        self.pos += n;
        Ok(n)
    }
}

struct ChainPbzm {
    pending: VecDeque<(String, Box<dyn Read + Send>)>,
    total: usize,
    cur: Option<ParPbzm>,
    threads: usize,
    done: u64,
    pub consumed: Arc<AtomicU64>,
}

impl Read for ChainPbzm {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        loop {
            if self.cur.is_none() {
                let Some((name, r)) = self.pending.pop_front() else {
                    return Ok(0);
                };
                eprintln!("\r[payload] {name} ({}/{})                    ", self.total - self.pending.len(), self.total);
                self.cur = Some(
                    ParPbzm::new(r, self.threads)
                        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, format!("{name}: {e:#}")))?,
                );
            }
            let cur = self.cur.as_mut().unwrap();
            let n = cur.read(buf)?;
            let c = cur.consumed.load(Ordering::Relaxed);
            if n == 0 {
                self.done += c;
                self.cur = None;
                self.consumed.store(self.done, Ordering::Relaxed);
                continue;
            }
            self.consumed.store(self.done + c, Ordering::Relaxed);
            return Ok(n);
        }
    }
}

struct ArcCursor {
    r: Arc<dyn ReadAt + Send + Sync>,
    pos: u64,
    end: u64,
}

impl Read for ArcCursor {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = buf.len().min((self.end - self.pos.min(self.end)) as usize);
        if n == 0 {
            return Ok(0);
        }
        let got = self.r.read_at(self.pos, &mut buf[..n])?;
        if got == 0 {
            return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "eof"));
        }
        self.pos += got as u64;
        Ok(got)
    }
}

fn open_hfs_from_dmg(dmg_path: &Path) -> Result<(Udif, Hfs)> {
    let f: Arc<dyn ReadAt + Send + Sync> = Arc::new(FileAt::open(dmg_path)?);
    let udif = Udif::open(f).context("opening UDIF")?;
    let hfs_idx = udif.find_hfs()?;
    let part: Arc<dyn ReadAt + Send + Sync> = Arc::new(udif.open_partition(hfs_idx)?);
    let hfs = Hfs::open(part).context("opening HFS+")?;
    Ok((udif, hfs))
}

fn find_update_zip(hfs: &Hfs) -> Result<String> {
    let dir = "com_apple_MobileAsset_MacSoftwareUpdate";
    let zip_name = hfs
        .list_dir(dir)?
        .into_iter()
        .filter(|(n, _)| n.ends_with(".zip"))
        .max_by_key(|(_, s)| s.unwrap_or(0))
        .map(|(n, _)| n)
        .ok_or_else(|| anyhow!("no update zip in {dir}"))?;
    Ok(format!("{dir}/{zip_name}"))
}

fn zip_member_reader(zf: Arc<dyn ReadAt + Send + Sync>, z: &Zip, member: &str) -> Result<(anathema_media::zip::Entry, Box<dyn Read + Send>)> {
    let e = z.find(member).ok_or_else(|| anyhow!("member not found: {member}"))?.clone();
    let start = z.data_offset(&e)?;
    let raw = BufReader::with_capacity(4 << 20, ArcCursor { r: zf, pos: start, end: start + e.csize });
    let r: Box<dyn Read + Send> = match e.method {
        0 => Box::new(raw),
        8 => Box::new(flate2::read::DeflateDecoder::new(raw)),
        m => bail!("unsupported zip method {m}"),
    };
    Ok((e, r))
}

// ============================================================================
// RIDIFF10 Cryptex Extractor
// ============================================================================

struct RidiffMeta {
    img_size: u64,
    extents: Vec<(u64, u64)>,
    forks: Vec<RidiffFork>,
    sum_fork_size: u64,
}

#[derive(Debug, Clone)]
struct RidiffFork {
    size: u64,
    compressed: u64,
    ext_idx: usize,
    patch0_off: u64,
}

fn parse_ridiff_meta(data: &[u8]) -> Result<RidiffMeta> {
    if data.len() < 64 { bail!("meta too short"); }
    let img_size = u64::from_le_bytes(data[32..40].try_into().unwrap());
    let ext_cnt = u64::from_le_bytes(data[48..56].try_into().unwrap()) as usize;
    let fork_cnt = u64::from_le_bytes(data[56..64].try_into().unwrap()) as usize;
    let mut off = 64usize;
    let mut extents = Vec::with_capacity(ext_cnt);
    for _ in 0..ext_cnt {
        let eo = u64::from_le_bytes(data[off..off + 8].try_into().unwrap());
        let es = u64::from_le_bytes(data[off + 8..off + 16].try_into().unwrap());
        off += 16;
        extents.push((eo, es));
    }
    let mut forks = Vec::with_capacity(fork_cnt);
    let mut patch0_off = 0u64;
    for i in 0..fork_cnt {
        let size = u64::from_le_bytes(data[off..off + 8].try_into().unwrap());
        let compressed = u64::from_le_bytes(data[off + 8..off + 16].try_into().unwrap());
        let _variant = u64::from_le_bytes(data[off + 16..off + 24].try_into().unwrap());
        let ext_idx = u64::from_le_bytes(data[off + 24..off + 32].try_into().unwrap()) as usize;
        let _ext_cnt_f = u64::from_le_bytes(data[off + 32..off + 40].try_into().unwrap()) as usize;
        let alg = data[off + 40];
        off += 41;
        let hdr_val = u64::from_le_bytes(data[off..off + 8].try_into().unwrap());
        off += 8;
        if alg == 14 {
            let nc = (hdr_val / 4) - 1;
            off += (nc as usize) * 4 + (nc.saturating_sub(1) as usize) * 8;
        } else {
            bail!("unsupported fork {i} alg={alg}");
        }
        forks.push(RidiffFork { size, compressed, ext_idx, patch0_off });
        patch0_off += size;
    }
    if off != data.len() {
        bail!("meta trailing bytes: parsed {off} of {}", data.len());
    }
    Ok(RidiffMeta { img_size, extents, forks, sum_fork_size: patch0_off })
}

#[derive(Debug, Clone)]
struct PbzmBlockIdx {
    file_off: u64,
    unc_off: u64,
    unc_size: usize,
    comp_size: usize,
}

fn index_pbzm(r: &dyn ReadAt, start: u64, end: u64) -> Result<Vec<PbzmBlockIdx>> {
    let mut hdr = [0u8; 12];
    r.read_exact_at(start, &mut hdr)?;
    if &hdr[..4] != b"pbzm" { bail!("not pbzm at {start:#x}"); }
    let mut pos = start + 12;
    let mut unc_off = 0u64;
    let mut blocks = Vec::new();
    while pos < end {
        let mut bh = [0u8; 16];
        r.read_exact_at(pos, &mut bh)?;
        let unc = u64::from_be_bytes(bh[0..8].try_into().unwrap()) as usize;
        let comp = u64::from_be_bytes(bh[8..16].try_into().unwrap()) as usize;
        pos += 16;
        blocks.push(PbzmBlockIdx { file_off: pos, unc_off, unc_size: unc, comp_size: comp });
        pos += comp as u64;
        unc_off += unc as u64;
    }
    Ok(blocks)
}

fn decode_pbzm_block(r: &dyn ReadAt, b: &PbzmBlockIdx) -> Result<Vec<u8>> {
    let mut cbuf = vec![0u8; b.comp_size];
    r.read_exact_at(b.file_off, &mut cbuf)?;
    decode_pbzm_chunk(cbuf, b.unc_size)
}

#[derive(Debug)]
enum CryptexSource {
    /// File is uncompressed or inline-compressed inside Region B (APFS skeleton).
    InlineOrRaw(u64), // inode id
    /// decmpfs type 9 (inline uncompressed after 0xcc marker)
    DecmpfsType9(Vec<u8>),
    /// Fork in Region A of patch0
    Fork { fork_idx: usize, patch0_off: u64, size: u64 },
}

#[derive(Debug)]
struct CryptexEntry {
    rel: String, // without leading '/'
    kind: char,  // 'd', 'f', 'l'
    mode: u16,
    mtime_secs: i64,
    size: u64,
    link: Option<String>,
    src: Option<CryptexSource>,
}

fn walk_apfs_cryptex(
    vol: &apfs::Volume,
    meta: &RidiffMeta,
    dir_id: u64,
    prefix: &str,
    skip_prefixes: &[String],
    out: &mut Vec<CryptexEntry>,
    stats: &mut BTreeMap<String, u64>,
) -> Result<()> {
    let mut entries = vol.list_dir(dir_id)?;
    entries.sort_by(|a, b| a.name.cmp(&b.name));
    for de in entries {
        let rel = if prefix.is_empty() { de.name.clone() } else { format!("{prefix}/{}", de.name) };
        if skip_prefixes.iter().any(|s| rel.starts_with(s)) {
            *stats.entry("skipped".into()).or_insert(0) += 1;
            continue;
        }
        let ino = vol.inode(de.id)?;
        let mtime_secs = (ino.mtime / 1_000_000_000) as i64;
        if ino.is_dir() {
            out.push(CryptexEntry { rel: rel.clone(), kind: 'd', mode: ino.mode & 0o7777, mtime_secs, size: 0, link: None, src: None });
            *stats.entry("dirs".into()).or_insert(0) += 1;
            walk_apfs_cryptex(vol, meta, ino.id, &rel, skip_prefixes, out, stats)?;
        } else if ino.is_symlink() {
            let target = vol.readlink(&ino)?;
            out.push(CryptexEntry { rel, kind: 'l', mode: ino.mode & 0o7777, mtime_secs, size: 0, link: Some(target), src: None });
            *stats.entry("symlinks".into()).or_insert(0) += 1;
        } else if ino.is_file() {
            if ino.compressed() {
                let h = vol.xattr(ino.id, "com.apple.decmpfs")?.ok_or_else(|| anyhow!("{rel}: UF_COMPRESSED without decmpfs"))?;
                if h.len() < 16 || &h[..4] != b"fpmc" {
                    bail!("{rel}: bad decmpfs magic");
                }
                let kind = u32::from_le_bytes(h[4..8].try_into().unwrap());
                let usize_ = u64::from_le_bytes(h[8..16].try_into().unwrap());
                *stats.entry(format!("decmpfs_{kind}")).or_insert(0) += 1;
                if kind == 14 {
                    let rsrc = vol.xattr(ino.id, "com.apple.ResourceFork")?.ok_or_else(|| anyhow!("{rel}: decmpfs 14 without ResourceFork"))?;
                    if rsrc.len() >= 12 && &rsrc[..4] == b"RFRK" {
                        let fi = u64::from_le_bytes(rsrc[4..12].try_into().unwrap()) as usize;
                        let fk = meta.forks.get(fi).ok_or_else(|| anyhow!("{rel}: bad fork idx {fi}"))?;
                        if fk.size != usize_ {
                            bail!("{rel}: fork[{fi}] size {} != decmpfs size {usize_}", fk.size);
                        }
                        if fk.compressed != rsrc.len() as u64 {
                            bail!("{rel}: fork[{fi}] comp {} != rsrc len {}", fk.compressed, rsrc.len());
                        }
                        out.push(CryptexEntry {
                            rel,
                            kind: 'f',
                            mode: ino.mode & 0o7777,
                            mtime_secs,
                            size: usize_,
                            link: None,
                            src: Some(CryptexSource::Fork { fork_idx: fi, patch0_off: fk.patch0_off, size: fk.size }),
                        });
                    } else {
                        // Small decmpfs 14 not stripped into a fork? Read directly via apfs!
                        *stats.entry("decmpfs_14_in_regb".into()).or_insert(0) += 1;
                        out.push(CryptexEntry {
                            rel,
                            kind: 'f',
                            mode: ino.mode & 0o7777,
                            mtime_secs,
                            size: usize_,
                            link: None,
                            src: Some(CryptexSource::InlineOrRaw(ino.id)),
                        });
                    }
                } else if kind == 9 {
                    let inline = &h[16..];
                    if inline.first() != Some(&0xcc) || inline.len() - 1 != usize_ as usize {
                        bail!("{rel}: unexpected decmpfs type 9 layout: len={} usize={usize_} head={:02x?}", inline.len(), &inline[..inline.len().min(8)]);
                    }
                    out.push(CryptexEntry {
                        rel,
                        kind: 'f',
                        mode: ino.mode & 0o7777,
                        mtime_secs,
                        size: usize_,
                        link: None,
                        src: Some(CryptexSource::DecmpfsType9(inline[1..].to_vec())),
                    });
                } else {
                    out.push(CryptexEntry {
                        rel,
                        kind: 'f',
                        mode: ino.mode & 0o7777,
                        mtime_secs,
                        size: usize_,
                        link: None,
                        src: Some(CryptexSource::InlineOrRaw(ino.id)),
                    });
                }
            } else {
                *stats.entry("raw_files".into()).or_insert(0) += 1;
                out.push(CryptexEntry {
                    rel,
                    kind: 'f',
                    mode: ino.mode & 0o7777,
                    mtime_secs,
                    size: ino.size,
                    link: None,
                    src: Some(CryptexSource::InlineOrRaw(ino.id)),
                });
            }
        }
    }
    Ok(())
}

fn keep_readable_mode(m: u32, is_dir: bool) -> u32 {
    let min = if is_dir { 0o700 } else { 0o600 };
    (m & 0o0777) | min
}

fn cmd_extract_ridiff(
    dmg_path: &Path,
    member: &str,
    out_dir: &Path,
    skip_prefixes: &[String],
    meta_prefix: &str,
    meta_out: Option<&Path>,
    verify_only: bool,
) -> Result<()> {
    let t0 = Instant::now();
    let (_udif, hfs) = open_hfs_from_dmg(dmg_path)?;
    let zip_path = find_update_zip(&hfs)?;
    let zf: Arc<dyn ReadAt + Send + Sync> = Arc::new(hfs.open_file(&zip_path)?);
    let z = Zip::open(&*zf)?;
    let e = z.find(member).ok_or_else(|| anyhow!("member not found: {member}"))?.clone();
    // RIDIFF10 is read at random offsets: a stored member is read in place, a deflated one (cryptex-app) is inflated
    // into a temp file first (unlinked once open)
    let (zf, base): (Arc<dyn ReadAt + Send + Sync>, u64) = if e.method == 0 {
        (zf.clone(), z.data_offset(&e)?)
    } else {
        let tmp = std::env::temp_dir().join(format!("m27_patch_{}.ridiff", std::process::id()));
        let mut f = File::create(&tmp).with_context(|| format!("creating {}", tmp.display()))?;
        let copied = z.copy_to(&e, &mut f, &mut |_| {});
        let opened = FileAt::open(&tmp);
        let _ = fs::remove_file(&tmp);
        let n = copied.with_context(|| format!("inflating {member}"))?;
        if n != e.size { bail!("{member}: inflated {n} bytes, the zip says {}", e.size); }
        (Arc::new(opened?), 0)
    };
    let mut fixed = [0u8; 30];
    zf.read_exact_at(base, &mut fixed)?;
    if &fixed[..8] != b"RIDIFF10" { bail!("not RIDIFF10"); }
    let variants = u16::from_le_bytes(fixed[8..10].try_into().unwrap()) as usize;
    let mut rest = vec![0u8; (3 + variants) * 8];
    zf.read_exact_at(base + 30, &mut rest)?;
    let meta_off = u64::from_le_bytes(rest[0..8].try_into().unwrap());
    let ctrl_off = u64::from_le_bytes(rest[8..16].try_into().unwrap());
    let patch0_off = u64::from_le_bytes(rest[16..24].try_into().unwrap());
    let diff_size = u64::from_le_bytes(rest[16 + variants * 8..24 + variants * 8].try_into().unwrap());

    let mut meta_comp = vec![0u8; (ctrl_off - meta_off) as usize];
    zf.read_exact_at(base + meta_off, &mut meta_comp)?;
    let mut meta_dec = Vec::new();
    ParPbzm::new(Box::new(io::Cursor::new(meta_comp)), 4)?.read_to_end(&mut meta_dec)?;
    let meta = parse_ridiff_meta(&meta_dec)?;

    let blocks = index_pbzm(&*zf, base + patch0_off, base + diff_size)?;
    let total_unc = blocks.last().map(|b| b.unc_off + b.unc_size as u64).unwrap_or(0);
    let ext_total: u64 = meta.extents.iter().map(|(_, s)| *s).sum();
    let reg_b_len = meta.img_size - ext_total;
    if meta.sum_fork_size + reg_b_len != total_unc {
        bail!("size mismatch: sum_fork({}) + reg_b({}) != total_unc({})", meta.sum_fork_size, reg_b_len, total_unc);
    }

    // Decode Region B blocks (in parallel via threads)
    let reg_b_blocks: Vec<&PbzmBlockIdx> = blocks.iter().filter(|b| b.unc_off + b.unc_size as u64 > meta.sum_fork_size).collect();
    eprintln!("[ridiff] {member}: decoding {} Region-B blocks ({:.1} MB)...", reg_b_blocks.len(), reg_b_len as f64 / 1e6);
    let mut reg_b = Vec::with_capacity(reg_b_len as usize);
    for b in &reg_b_blocks {
        let dec = decode_pbzm_block(&*zf, b)?;
        let s = if b.unc_off < meta.sum_fork_size { (meta.sum_fork_size - b.unc_off) as usize } else { 0 };
        reg_b.extend_from_slice(&dec[s..]);
    }
    assert_eq!(reg_b.len() as u64, reg_b_len);

    // Build sparse skeleton APFS in temp file
    let skel_path = std::env::temp_dir().join(format!("m27_skel_{}.apfs", std::process::id()));
    {
        let mut sorted_ext = meta.extents.clone();
        sorted_ext.sort_by_key(|x| x.0);
        let mut f = File::create(&skel_path)?;
        f.set_len(meta.img_size)?;
        let mut pos = 0u64;
        let mut bpos = 0usize;
        for (eo, es) in &sorted_ext {
            if *eo > pos {
                let n = (*eo - pos) as usize;
                f.seek(SeekFrom::Start(pos))?;
                f.write_all(&reg_b[bpos..bpos + n])?;
                bpos += n;
            }
            pos = *eo + *es;
        }
        if pos < meta.img_size {
            let n = (meta.img_size - pos) as usize;
            f.seek(SeekFrom::Start(pos))?;
            f.write_all(&reg_b[bpos..bpos + n])?;
            bpos += n;
        }
        assert_eq!(bpos, reg_b.len());
        for (fi, fork) in meta.forks.iter().enumerate() {
            let (eo, _) = meta.extents[fork.ext_idx];
            let mut tag = [0u8; 12];
            tag[0..4].copy_from_slice(b"RFRK");
            tag[4..12].copy_from_slice(&(fi as u64).to_le_bytes());
            f.seek(SeekFrom::Start(eo))?;
            f.write_all(&tag)?;
        }
        f.flush()?;
    }

    let c = apfs::Container::open(Box::new(FileAt::open(&skel_path)?))?;
    let vol = c.open_volume(0)?;
    eprintln!("[ridiff] volume {:?}, walking APFS tree...", vol.info.name);
    let mut entries = Vec::new();
    let mut stats = BTreeMap::new();
    walk_apfs_cryptex(&vol, &meta, 2, "", skip_prefixes, &mut entries, &mut stats)?;
    let total_wanted_bytes: u64 = entries.iter().map(|e| e.size).sum();
    eprintln!("[ridiff] walked {} entries ({:.2} GB wanted), stats={:?}", entries.len(), total_wanted_bytes as f64 / 1e9, stats);

    if verify_only {
        drop(vol);
        drop(c);
        let _ = fs::remove_file(&skel_path);
        return Ok(());
    }

    fs::create_dir_all(out_dir)?;
    let mut meta_w = if let Some(mp) = meta_out {
        Some(BufWriter::new(fs::OpenOptions::new().create(true).append(true).open(mp)?))
    } else {
        None
    };

    // Pass 1: create dirs, symlinks, raw/inline/type9 files, and collect fork jobs grouped by fork_idx!
    // Multiple paths may share a fork (APFS clones/hardlinks): map fork_idx -> Vec<PathBuf>
    let mut fork_targets: BTreeMap<usize, (u64, u64, Vec<(PathBuf, u16)>)> = BTreeMap::new();
    for ent in &entries {
        let dest = out_dir.join(&ent.rel);
        if let Some(mw) = &mut meta_w {
            let full_rel = if meta_prefix.is_empty() { ent.rel.clone() } else { format!("{meta_prefix}/{}", ent.rel) };
            let link_str = ent.link.as_deref().unwrap_or("");
            writeln!(mw, "{full_rel}\t{}\t{:o}\t0\t0\t{}\t{}\t{link_str}", ent.kind, ent.mode, ent.mtime_secs, ent.size)?;
        }
        match ent.kind {
            'd' => {
                fs::create_dir_all(&dest)?;
                fs::set_permissions(&dest, fs::Permissions::from_mode(keep_readable_mode(ent.mode as u32, true)))?;
            }
            'l' => {
                if let Some(p) = dest.parent() { fs::create_dir_all(p)?; }
                if dest.symlink_metadata().is_ok() { let _ = fs::remove_file(&dest); }
                std::os::unix::fs::symlink(ent.link.as_deref().unwrap(), &dest)?;
            }
            'f' => {
                if let Some(p) = dest.parent() { fs::create_dir_all(p)?; }
                match ent.src.as_ref().unwrap() {
                    CryptexSource::DecmpfsType9(bytes) => {
                        fs::write(&dest, bytes)?;
                        fs::set_permissions(&dest, fs::Permissions::from_mode(keep_readable_mode(ent.mode as u32, false)))?;
                    }
                    CryptexSource::InlineOrRaw(ino_id) => {
                        let ino = vol.inode(*ino_id)?;
                        let mut f = BufWriter::new(File::create(&dest)?);
                        vol.write_file(&ino, &mut f, &mut |_| {})?;
                        f.flush()?;
                        fs::set_permissions(&dest, fs::Permissions::from_mode(keep_readable_mode(ent.mode as u32, false)))?;
                    }
                    CryptexSource::Fork { fork_idx, patch0_off, size } => {
                        fork_targets
                            .entry(*fork_idx)
                            .or_insert_with(|| (*patch0_off, *size, Vec::new()))
                            .2
                            .push((dest, ent.mode));
                    }
                }
            }
            _ => {}
        }
    }
    if let Some(mw) = &mut meta_w { mw.flush()?; }
    drop(vol);
    drop(c);
    let _ = fs::remove_file(&skel_path);

    // Pass 2: Stream ONLY the pbzm blocks covering wanted forks!
    // Sort fork jobs by patch0_off (already sorted since fork_idx order == patch0_off order!).
    let mut jobs: Vec<(u64, u64, Vec<(PathBuf, u16)>)> = fork_targets.into_values().collect();
    jobs.sort_by_key(|x| x.0);

    // Determine which pbzm blocks are needed
    let mut needed = vec![false; blocks.len()];
    let mut bi = 0usize;
    for (start, size, _) in &jobs {
        let end = start + size;
        while bi < blocks.len() && blocks[bi].unc_off + blocks[bi].unc_size as u64 <= *start {
            bi += 1;
        }
        let mut j = bi;
        while j < blocks.len() && blocks[j].unc_off < end {
            needed[j] = true;
            j += 1;
        }
    }
    let needed_indices: Vec<usize> = (0..blocks.len()).filter(|&i| needed[i]).collect();
    eprintln!("[ridiff] decoding {}/{} pbzm blocks for {} wanted forks...", needed_indices.len(), blocks.len(), jobs.len());

    // Parallel block decode queue (preserve order)
    let threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4).min(8);
    let (tx, rx) = mpsc::sync_channel::<Result<(u64, Vec<u8>)>>(threads * 2);
    let blocks_arc = Arc::new(blocks);
    let needed_arc = Arc::new(needed_indices);
    let zf_bg = zf.clone();
    let producer = std::thread::spawn(move || {
        let mut q: VecDeque<std::thread::JoinHandle<Result<(u64, Vec<u8>)>>> = VecDeque::new();
        for &idx in needed_arc.iter() {
            let b = blocks_arc[idx].clone();
            let mut cbuf = vec![0u8; b.comp_size];
            if let Err(e) = zf_bg.read_exact_at(b.file_off, &mut cbuf) {
                let _ = tx.send(Err(anyhow!("read block {idx}: {e}")));
                return;
            }
            q.push_back(std::thread::spawn(move || {
                let dec = decode_pbzm_chunk(cbuf, b.unc_size)?;
                Ok((b.unc_off, dec))
            }));
            if q.len() >= threads {
                let res = q.pop_front().unwrap().join().unwrap_or_else(|_| Err(anyhow!("worker panic")));
                if tx.send(res).is_err() { return; }
            }
        }
        while let Some(h) = q.pop_front() {
            let res = h.join().unwrap_or_else(|_| Err(anyhow!("worker panic")));
            if tx.send(res).is_err() { return; }
        }
    });

    // Consume decoded blocks in order and feed active fork writers
    let mut job_idx = 0usize;
    let mut cur_file: Option<(BufWriter<File>, u64, Vec<(PathBuf, u16)>)> = None; // (writer, remaining, all_targets)
    let mut written_bytes = 0u64;
    let mut last_log = Instant::now();

    for res in rx {
        let (b_off, data) = res?;
        let b_end = b_off + data.len() as u64;
        let mut cursor = b_off;
        while cursor < b_end {
            // If no current file open, advance to next job
            if cur_file.is_none() {
                if job_idx >= jobs.len() { break; }
                let (j_start, j_size) = (jobs[job_idx].0, jobs[job_idx].1);
                if j_start >= b_end { break; }
                if j_start > cursor { cursor = j_start; }
                let targets = std::mem::take(&mut jobs[job_idx].2);
                let first_path = &targets[0].0;
                let f = BufWriter::with_capacity(1 << 20, File::create(first_path).with_context(|| format!("creating {}", first_path.display()))?);
                cur_file = Some((f, j_size, targets));
                job_idx += 1;
            }
            if let Some((ref mut w, ref mut rem, _)) = cur_file {
                let avail = (b_end - cursor) as usize;
                let take = avail.min(*rem as usize);
                let slice_start = (cursor - b_off) as usize;
                w.write_all(&data[slice_start..slice_start + take])?;
                cursor += take as u64;
                *rem -= take as u64;
                written_bytes += take as u64;
                if *rem == 0 {
                    let (mut w, _, targets) = cur_file.take().unwrap();
                    w.flush()?;
                    drop(w);
                    let first = &targets[0].0;
                    fs::set_permissions(first, fs::Permissions::from_mode(keep_readable_mode(targets[0].1 as u32, false)))?;
                    for (extra, emode) in &targets[1..] {
                        if extra.symlink_metadata().is_ok() { let _ = fs::remove_file(extra); }
                        if fs::hard_link(first, extra).is_err() {
                            fs::copy(first, extra)?;
                        }
                        fs::set_permissions(extra, fs::Permissions::from_mode(keep_readable_mode(*emode as u32, false)))?;
                    }
                }
            }
        }
        if last_log.elapsed().as_secs() >= 2 {
            eprint!("\r[ridiff] {:.2} / {:.2} GB   ", written_bytes as f64 / 1e9, total_wanted_bytes as f64 / 1e9);
            last_log = Instant::now();
        }
    }
    let _ = producer.join();
    if cur_file.is_some() || job_idx != jobs.len() {
        bail!("incomplete fork extraction: job_idx={job_idx}/{} cur_file_open={}", jobs.len(), cur_file.is_some());
    }
    eprintln!("\r[ridiff] done {member}: {:.2} GB in {:.1}s                     ", written_bytes as f64 / 1e9, t0.elapsed().as_secs_f64());
    Ok(())
}

// ============================================================================
// System Payload Extractor (payload.000..NNN + links.txt + fixup.manifest)
// ============================================================================

#[derive(Debug, Clone)]
struct MetaRec {
    kind: char,
    mode: u32,
    uid: u32,
    gid: u32,
    mtime: i64,
    size: u64,
    flags: u64,
    link: String,
}

fn cmd_extract_payload(dmg_path: &Path, out_dir: &Path, meta_out: &Path) -> Result<()> {
    let t0 = Instant::now();
    let (_udif, hfs) = open_hfs_from_dmg(dmg_path)?;
    let zip_path = find_update_zip(&hfs)?;
    let zf: Arc<dyn ReadAt + Send + Sync> = Arc::new(hfs.open_file(&zip_path)?);
    let z = Zip::open(&*zf)?;

    let mut chunks: Vec<anathema_media::zip::Entry> = z
        .entries
        .iter()
        .filter(|e| {
            e.name.strip_prefix("AssetData/payloadv2/payload.")
                .is_some_and(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
        })
        .cloned()
        .collect();
    chunks.sort_by(|a, b| a.name.cmp(&b.name));
    if chunks.is_empty() { bail!("no payload.NNN in update zip"); }

    let total_comp: u64 = chunks.iter().map(|e| e.csize).sum();
    let mut pending = VecDeque::new();
    for e in &chunks {
        let (_, r) = zip_member_reader(zf.clone(), &z, &e.name)?;
        pending.push_back((e.name.clone(), r));
    }

    fs::create_dir_all(out_dir)?;
    let threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4).min(8);
    let consumed = Arc::new(AtomicU64::new(0));
    let chain = ChainPbzm { pending, total: chunks.len(), cur: None, threads, done: 0, consumed: consumed.clone() };

    let mut meta_map: BTreeMap<String, MetaRec> = BTreeMap::new();
    let mut files = 0u64;
    let mut dirs = 0u64;
    let mut symlinks = 0u64;
    let mut bytes = 0u64;
    let mut last_log = Instant::now();

    aa::for_each(chain, |ent, r| {
        if last_log.elapsed().as_secs() >= 2 {
            eprint!(
                "\r[payload] {:.2}/{:.2} GB comp | {} files, {:.2} GB out   ",
                consumed.load(Ordering::Relaxed) as f64 / 1e9,
                total_comp as f64 / 1e9,
                files,
                bytes as f64 / 1e9
            );
            last_log = Instant::now();
        }
        let path = ent.path.as_str();
        if path.is_empty() {
            return Ok(());
        }
        if path.starts_with('/') || path.split('/').any(|c| c.is_empty() || c == "." || c == "..") {
            bail!("unsafe archive path {path:?}");
        }
        let dest = out_dir.join(path);
        let mode = ent.mode.unwrap_or(if ent.kind == aa::Kind::Dir { 0o755 } else { 0o644 });
        let uid = ent.uid.unwrap_or(0);
        let gid = ent.gid.unwrap_or(0);
        let mtime = ent.mtime.map(|t| t.secs).unwrap_or(0);
        let flags = ent.flags.unwrap_or(0);

        match ent.kind {
            aa::Kind::Dir => {
                fs::create_dir_all(&dest)?;
                fs::set_permissions(&dest, fs::Permissions::from_mode(keep_readable_mode(mode, true)))?;
                meta_map.insert(path.to_string(), MetaRec { kind: 'd', mode, uid, gid, mtime, size: 0, flags, link: String::new() });
                dirs += 1;
            }
            aa::Kind::File => {
                if let Some(p) = dest.parent() { fs::create_dir_all(p)?; }
                if dest.symlink_metadata().is_ok() { let _ = fs::remove_file(&dest); }
                let mut f = BufWriter::with_capacity(256 << 10, File::create(&dest)?);
                let n = io::copy(r, &mut f)?;
                f.flush()?;
                fs::set_permissions(&dest, fs::Permissions::from_mode(keep_readable_mode(mode, false)))?;
                meta_map.insert(path.to_string(), MetaRec { kind: 'f', mode, uid, gid, mtime, size: n, flags, link: String::new() });
                files += 1;
                bytes += n;
            }
            aa::Kind::Symlink => {
                let target = ent.link.as_deref().ok_or_else(|| anyhow!("{path}: symlink without target"))?;
                if let Some(p) = dest.parent() { fs::create_dir_all(p)?; }
                if dest.symlink_metadata().is_ok() { let _ = fs::remove_file(&dest); }
                std::os::unix::fs::symlink(target, &dest)?;
                meta_map.insert(path.to_string(), MetaRec { kind: 'l', mode, uid, gid, mtime, size: 0, flags, link: target.to_string() });
                symlinks += 1;
            }
            _ => {}
        }
        Ok(())
    })?;
    eprintln!("\r[payload] extracted {files} files, {dirs} dirs, {symlinks} symlinks ({:.2} GB) in {:.1}s", bytes as f64 / 1e9, t0.elapsed().as_secs_f64());

    // Step 2: Apply AssetData/payloadv2/links.txt (hardlinks for deduplicated files)
    if let Ok((_, mut lr)) = zip_member_reader(zf.clone(), &z, "AssetData/payloadv2/links.txt") {
        let mut text = String::new();
        lr.read_to_string(&mut text)?;
        let mut cur_src: Option<String> = None;
        let mut linked = 0u64;
        let mut missing_src = 0u64;
        for line in text.lines() {
            if let Some(src) = line.strip_prefix('=') {
                cur_src = Some(src.trim_start_matches('/').to_string());
            } else if let Some(dst) = line.strip_prefix('+') {
                let dst = dst.trim_start_matches('/');
                if let Some(ref src) = cur_src {
                    let sp = out_dir.join(src);
                    let dp = out_dir.join(dst);
                    if sp.exists() {
                        if let Some(p) = dp.parent() { fs::create_dir_all(p)?; }
                        if dp.symlink_metadata().is_ok() { let _ = fs::remove_file(&dp); }
                        if fs::hard_link(&sp, &dp).is_err() {
                            fs::copy(&sp, &dp)?;
                        }
                        if let Some(m) = meta_map.get(src).cloned() {
                            meta_map.insert(dst.to_string(), m);
                        }
                        linked += 1;
                    } else {
                        missing_src += 1;
                    }
                }
            }
        }
        eprintln!("[links.txt] created {linked} hardlinks (missing_src={missing_src})");
    }

    // Step 3: Apply AssetData/payloadv2/fixup.manifest (symlinks, empty dirs, authoritative metadata)
    if let Ok((_, fr)) = zip_member_reader(zf.clone(), &z, "AssetData/payloadv2/fixup.manifest") {
        let pr = ParPbzm::new(fr, threads)?;
        let mut fix_symlinks = 0u64;
        let mut fix_dirs = 0u64;
        let mut fix_meta = 0u64;
        let mut fix_missing_files = 0u64;
        let mut fix_missing_sample: Vec<String> = Vec::new();
        aa::for_each(pr, |ent, _r| {
            let path = ent.path.as_str();
            if path.is_empty() { return Ok(()); }
            if path.starts_with('/') || path.split('/').any(|c| c.is_empty() || c == "." || c == "..") {
                return Ok(());
            }
            let dest = out_dir.join(path);
            match ent.kind {
                aa::Kind::Dir => {
                    if !dest.exists() {
                        fs::create_dir_all(&dest)?;
                        fix_dirs += 1;
                    }
                    let rec = meta_map.entry(path.to_string()).or_insert(MetaRec {
                        kind: 'd', mode: 0o755, uid: 0, gid: 0, mtime: 0, size: 0, flags: 0, link: String::new()
                    });
                    if let Some(m) = ent.mode { rec.mode = m; }
                    if let Some(u) = ent.uid { rec.uid = u; }
                    if let Some(g) = ent.gid { rec.gid = g; }
                    if let Some(t) = ent.mtime { rec.mtime = t.secs; }
                    if let Some(fl) = ent.flags { rec.flags = fl; }
                    fix_meta += 1;
                }
                aa::Kind::Symlink => {
                    if let Some(target) = ent.link.as_deref() {
                        if dest.symlink_metadata().is_err() {
                            if let Some(p) = dest.parent() { fs::create_dir_all(p)?; }
                            std::os::unix::fs::symlink(target, &dest)?;
                            fix_symlinks += 1;
                        }
                        let rec = meta_map.entry(path.to_string()).or_insert(MetaRec {
                            kind: 'l', mode: 0o755, uid: 0, gid: 0, mtime: 0, size: 0, flags: 0, link: target.to_string()
                        });
                        if let Some(m) = ent.mode { rec.mode = m; }
                        if let Some(u) = ent.uid { rec.uid = u; }
                        if let Some(g) = ent.gid { rec.gid = g; }
                        if let Some(t) = ent.mtime { rec.mtime = t.secs; }
                        if let Some(fl) = ent.flags { rec.flags = fl; }
                        rec.link = target.to_string();
                        fix_meta += 1;
                    }
                }
                aa::Kind::File => {
                    if let Some(rec) = meta_map.get_mut(path) {
                        if let Some(m) = ent.mode { rec.mode = m; }
                        if let Some(u) = ent.uid { rec.uid = u; }
                        if let Some(g) = ent.gid { rec.gid = g; }
                        if let Some(t) = ent.mtime { rec.mtime = t.secs; }
                        if let Some(fl) = ent.flags { rec.flags = fl; }
                        fix_meta += 1;
                    } else {
                        fix_missing_files += 1;
                        if fix_missing_sample.len() < 20 {
                            fix_missing_sample.push(path.to_string());
                        }
                        // If file doesn't exist on disk yet, create empty placeholder only if it's a known empty file?
                        // Wait: log first so we see what is missing!
                    }
                }
                _ => {}
            }
            Ok(())
        })?;
        eprintln!("[fixup.manifest] added {fix_dirs} dirs, {fix_symlinks} symlinks, updated {fix_meta} metadata entries, missing_files={fix_missing_files} sample={fix_missing_sample:?}");
    }

    // Write metadata manifest
    let mut mw = BufWriter::new(File::create(meta_out)?);
    writeln!(mw, "# path\tkind\tmode_oct\tuid\tgid\tmtime\tsize\tlink")?;
    for (p, r) in &meta_map {
        writeln!(mw, "{p}\t{}\t{:o}\t{}\t{}\t{}\t{}\t{}", r.kind, r.mode, r.uid, r.gid, r.mtime, r.size, r.link)?;
    }
    mw.flush()?;
    eprintln!("[payload] wrote {} metadata records to {}", meta_map.len(), meta_out.display());
    Ok(())
}

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("extract-ridiff") => {
            // extract-ridiff <dmg> <member> <out_dir> [--skip P] [--meta-prefix P] [--meta-out F] [--verify-only]
            if args.len() < 4 { usage() }
            let dmg = Path::new(&args[1]);
            let member = &args[2];
            let out_dir = Path::new(&args[3]);
            let mut skips = Vec::new();
            let mut meta_prefix = String::new();
            let mut meta_out: Option<PathBuf> = None;
            let mut verify_only = false;
            let mut i = 4;
            while i < args.len() {
                match args[i].as_str() {
                    "--skip" | "--meta-prefix" | "--meta-out" if i + 1 >= args.len() => usage(),
                    "--skip" => { skips.push(args[i + 1].clone()); i += 2; }
                    "--meta-prefix" => { meta_prefix = args[i + 1].clone(); i += 2; }
                    "--meta-out" => { meta_out = Some(PathBuf::from(&args[i + 1])); i += 2; }
                    "--verify-only" => { verify_only = true; i += 1; }
                    other => bail!("unknown flag {other}"),
                }
            }
            cmd_extract_ridiff(dmg, member, out_dir, &skips, &meta_prefix, meta_out.as_deref(), verify_only)
        }
        Some("extract-payload") => {
            // extract-payload <dmg> <out_dir> <meta_out>
            if args.len() != 4 { usage() }
            cmd_extract_payload(Path::new(&args[1]), Path::new(&args[2]), Path::new(&args[3]))
        }
        _ => usage(),
    }
}

fn usage() -> ! {
    eprintln!("usage:\n  m27src extract-payload <dmg> <out_dir> <meta_out>\n  m27src extract-ridiff <dmg> <member> <out_dir> [--skip P] [--meta-prefix P] [--meta-out F] [--verify-only]");
    std::process::exit(1)
}
