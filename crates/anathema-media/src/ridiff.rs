//! RIDIFF10: Apple's raw-image patch format ("ImageDiff"), as shipped in the macOS 27 installer's
//! `AssetData/payloadv2/image_patches/` for the cryptex images. This module applies the *full*
//! (no baseline) variant and writes the raw APFS container image it describes.
//!
//! Everything below was worked out from the 26C5056a `cryptex-system-rosetta` patch. Status marks:
//! CONFIRMED = checked against the real patch (exact sizes, positions, APFS magic, file contents);
//! GUESS = plausible reading with no check yet.
//!
//! # File layout
//!
//! ```text
//! 0x00  "RIDIFF10"                                                    CONFIRMED
//! 0x08  22 bytes: 01 00 01 00 00 00 00 00 00 00 01 00 00 00 00 00 00 00 + u32 LE at 0x1a
//!       (version / variant count / control count / flags; the u32 is 112155688 for rosetta,
//!        62610472 for arm64e, 34165227 for the app patch: GUESS "excess space bound for in
//!        place application". Not interpreted here; the patch is validated structurally.)
//! 0x1e  u64 LE x 4: start of stream 0, 1, 2 and the end of the patch (= file size) CONFIRMED
//! 0x3e  stream 0, stream 1, stream 2, each a `pbzm` container
//! ```
//!
//! A `pbzm` container is `"pbzm"`, a BE u64 nominal block size (1 MiB), then chunks of
//! `[BE u64 uncompressed size][BE u64 stored size][payload]`; the payload is stored as is when
//! the sizes are equal, otherwise one LZRAVEN stream (`2B 00 CA EC`). CONFIRMED. (`pbzx` with xz
//! chunks is accepted too, the macOS 26 flavour.)
//!
//! Stream 0, "metadata" (all little endian, packed, no padding; CONFIRMED by parsing exactly to
//! the last byte, 3,840,382 bytes, with every cross check below holding):
//!
//! ```text
//! [32]  digest of the finished image (SHA-256 sized; see "Digest")           GUESS (not yet
//!                                                                            matched, see below)
//! u64   image size in bytes (0x1d7a00000 = 7,912,554,496 for rosetta)        CONFIRMED
//! u64   24 (constant; GUESS: byte size of this counts block, three u64)
//! u64   number of extents (2885)                                             CONFIRMED
//! u64   number of forks (2882)                                               CONFIRMED
//! extent[n]: u64 image offset, u64 length. Where a fork's compressed bytes live.
//! fork[n]:
//!   u64 size      uncompressed size of the file's data
//!   u64 csize     size of the compressed fork stream (offset table + chunks)
//!   u64 kind      1 (GUESS: resource fork) -- anything else is rejected
//!   u64 first     index of the fork's first extent; it owns `count` consecutive extents
//!   u64 count
//!   u8  type      14: decmpfs type 14 = LZBITMAP chunks in the resource fork -- anything else
//!                 is rejected
//!   chunk[ceil(size / 65536)]: u64 offset in the fork stream, u32 stored length
//! ```
//!
//! Every extent belongs to exactly one fork. The fork stream is laid over its extents in order
//! (the extents are bigger than needed, the tail is zero) and is exactly what APFS keeps in the
//! `com.apple.ResourceFork` stream of a type 14 file: a table of `n + 1` LE u32 chunk offsets
//! (the first is `4 * (n + 1)`, the last is `csize`), then the chunks. Chunk `i` holds the
//! `ZBM\x09` (LZBITMAP) encoding of 64 KiB of the file, zero padded up to the stored length from
//! the chunk record, or `0xff` followed by the raw data when the data does not compress
//! (stored length = data length + 1). CONFIRMED against the stored 26C60 files on a live Mac:
//! `libcompression` algorithm 0x702 output is a byte exact prefix of the on-disk chunk and the
//! stored length is `e + (e >> 6) + 32` for an encoding of `e` bytes (299 of 300 random chunks
//! of a 940 MB cache, the 300th was stored raw because `e` exceeded the raw size).
//!
//! Stream 1, "controls": 16 byte records `[u64 a][u64 b]`. The rosetta patch has exactly one,
//! `a = 0`, `b = total literal length`. CONFIRMED structurally; the meaning of `a` is GUESS
//! (length of a diff run against a baseline image: a full patch has none).
//!
//! Stream 2, "literal": the data the image is made of, 20,352,118,530 bytes for rosetta. CONFIRMED:
//! first the uncompressed contents of every fork in table order (`sum(size)` bytes), then every
//! byte of the image that no extent covers (APFS metadata and all uncompressed data), in
//! ascending image offset (`sum(gaps)` bytes). The two add up to the stream length exactly.
//! Nothing is stored for the zero padding inside extents.
//!
//! # What applying means
//!
//! The patch holds file *contents* and chunk sizes, not the compressed bytes. To rebuild the
//! image the applier has to run the LZBITMAP encoder over every 64 KiB of every fork. Apple's
//! encoder is a heuristic one. This module uses `libcompression` itself when it is there
//! (macOS), which reproduces the original bytes for all but a handful of chunks (4 of 306,333 in
//! the rosetta patch, all in the huge `aot_shared_cache` forks: the encoder that made the patch
//! was a slightly different build), and otherwise a portable encoder ([`lzbitmap`]) that writes
//! the same format. The portable path does not try to match Apple's bytes. It packs each fork's
//! chunks back to back with a fresh offset table (the table is self describing, a reader only
//! uses the offsets) and fails if a fork does not fit the `csize` the patch gives it. The files
//! decode to the same contents either way, and the APFS seal still holds because the sealed
//! data hashes cover the decoded file contents (CONFIRMED: all 1,221,828 hash records of the
//! rosetta image verify against decoded files), but the compressed bytes and so the image digest
//! differ. [`Report::encoder`] says which one ran.
//!
//! # Digest
//!
//! With the system encoder the SHA-256 of the output is checked against the 32 bytes at the
//! start of stream 0 (see [`Report::digest_ok`]). GUESS: those are the SHA-256 of the image the
//! original encoder made. It is not the hash of the literal stream, of its fork part or of its
//! plain part (checked), and on macOS 26C60 `libcompression` does not reproduce it, because 4
//! chunks come out a few dozen bytes different from what the patch recorded, so the check is
//! informational: [`Report::digest_ok`] is `Some(false)` there. Patches that need a baseline image (the
//! `.x1` ones, `ImagePatchBaselineTag`) are not supported: `base` is accepted so callers do
//! not have to change when it is, but a patch that needs one gets an error.

pub mod lzbitmap;

use crate::readat::ReadAt;
use anyhow::{anyhow, bail, ensure, Context, Result};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Mutex;
use std::thread;

const MAGIC: &[u8; 8] = b"RIDIFF10";
const HEADER_LEN: u64 = 0x3e;
/// Uncompressed bytes per decmpfs chunk.
const BLOCK: usize = 65536;
const FORK_KIND_RSRC: u64 = 1;
const DECMPFS_LZBITMAP_RSRC: u8 = 14;
/// A pbzm chunk is 1 MiB in practice; anything much larger is corrupt input.
const MAX_PBZM_CHUNK: u64 = 1 << 26;
/// Decoded literal data held ahead of the consumer.
const LITERAL_BUDGET: u64 = 192 << 20;
/// Blocks encoded per parallel batch (16 MiB of input).
const BATCH_BLOCKS: usize = 256;
const MAX_META: u64 = 1 << 30;

/// Which LZBITMAP encoder to run.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Encoder {
    /// The system's (`libcompression`) when it can do it, else the portable one.
    #[default]
    Auto,
    /// `libcompression` only (macOS). Reproduces Apple's bytes. Error where it is missing.
    System,
    /// The portable encoder: always valid, never bit identical to Apple's.
    Portable,
}

#[derive(Clone, Debug)]
pub struct Options {
    pub encoder: Encoder,
    /// Hash the output and compare with the digest in the patch (only meaningful with the
    /// system encoder; skipped otherwise). Costs one read of the image.
    pub verify_digest: bool,
    /// Worker threads (0 = all cores).
    pub threads: usize,
}

impl Default for Options {
    fn default() -> Self {
        Options { encoder: Encoder::Auto, verify_digest: true, threads: 0 }
    }
}

#[derive(Debug, Clone, Default)]
pub struct Report {
    pub image_size: u64,
    pub forks: u64,
    pub extents: u64,
    /// 64 KiB blocks run through the encoder.
    pub chunks: u64,
    pub literal_bytes: u64,
    /// Bytes of the image outside any fork (metadata and plain data).
    pub plain_bytes: u64,
    /// Compressed fork bytes written (offset tables and chunks, with padding).
    pub fork_bytes: u64,
    /// Zero bytes of the image left as holes.
    pub sparse_bytes: u64,
    /// "system" or "portable".
    pub encoder: &'static str,
    /// Chunks whose encoded size did not follow `stored = e + (e >> 6) + 32` (always 0 with the
    /// system encoder on a matching patch; informational with the portable one).
    pub size_mismatches: u64,
    /// The first few such chunks: (fork, chunk, input bytes, encoded bytes, stored bytes).
    pub mismatch_samples: Vec<(usize, usize, usize, usize, usize)>,
    /// The digest recorded in the patch.
    pub digest: [u8; 32],
    /// SHA-256 of the written image when it was computed.
    pub actual_digest: Option<[u8; 32]>,
    /// `Some(true)` when the written image hashes to the recorded digest.
    pub digest_ok: Option<bool>,
}

// ---------------------------------------------------------------------------------------
// Header and containers
// ---------------------------------------------------------------------------------------

/// Byte range `[start, end)` of a stream inside the patch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Span {
    pub start: u64,
    pub end: u64,
}

#[derive(Clone, Debug)]
pub struct Header {
    /// Bytes 0x08..0x1e, not interpreted.
    pub flags: [u8; 22],
    pub meta: Span,
    pub controls: Span,
    pub literal: Span,
}

pub fn parse_header(patch: &dyn ReadAt) -> Result<Header> {
    ensure!(patch.len() >= HEADER_LEN, "RIDIFF10: file too short ({} bytes)", patch.len());
    let h = patch.read_vec(0, HEADER_LEN as usize).context("RIDIFF10: reading the header")?;
    ensure!(&h[..8] == MAGIC, "not a RIDIFF10 patch");
    let mut flags = [0u8; 22];
    flags.copy_from_slice(&h[8..30]);
    let t: Vec<u64> = (0..4).map(|i| u64::from_le_bytes(h[30 + i * 8..38 + i * 8].try_into().unwrap())).collect();
    ensure!(t[3] == patch.len(), "RIDIFF10: header says the patch is {} bytes, the file has {}", t[3], patch.len());
    ensure!(t[0] >= HEADER_LEN, "RIDIFF10: stream 0 starts inside the header");
    // Every stream is at least a pbzm header (12 bytes).
    for i in 0..3 {
        ensure!(t[i] <= t[i + 1] && t[i + 1] - t[i] >= 12, "RIDIFF10: stream {i} range {}..{} is invalid", t[i], t[i + 1]);
    }
    Ok(Header {
        flags,
        meta: Span { start: t[0], end: t[1] },
        controls: Span { start: t[1], end: t[2] },
        literal: Span { start: t[2], end: t[3] },
    })
}

/// Sequential reader of the chunks of a pbzm / pbzx container.
struct Pbzm<'a> {
    src: &'a dyn ReadAt,
    pos: u64,
    end: u64,
}

impl<'a> Pbzm<'a> {
    fn open(src: &'a dyn ReadAt, span: Span) -> Result<Self> {
        let head = src.read_vec(span.start, 12).context("pbzm header")?;
        ensure!(&head[..4] == b"pbzm" || &head[..4] == b"pbzx", "stream is not a pbzm container");
        Ok(Pbzm { src, pos: span.start + 12, end: span.end })
    }

    /// Next `(uncompressed size, stored payload)`, `None` at the end.
    fn next(&mut self) -> Result<Option<(u64, Vec<u8>)>> {
        if self.pos == self.end {
            return Ok(None);
        }
        ensure!(self.end - self.pos >= 16, "pbzm chunk header truncated");
        let h = self.src.read_vec(self.pos, 16).context("pbzm chunk header")?;
        let usize_ = u64::from_be_bytes(h[..8].try_into().unwrap());
        let csize = u64::from_be_bytes(h[8..].try_into().unwrap());
        ensure!(usize_ <= MAX_PBZM_CHUNK && csize <= MAX_PBZM_CHUNK + 4096, "pbzm chunk sizes {usize_}/{csize} are implausible");
        ensure!(csize <= self.end - self.pos - 16, "pbzm chunk runs past the end of its stream");
        let data = self.src.read_vec(self.pos + 16, csize as usize).context("pbzm chunk payload")?;
        self.pos += 16 + csize;
        Ok(Some((usize_, data)))
    }
}

fn decode_chunk(usize_: u64, data: Vec<u8>) -> Result<Vec<u8>> {
    if data.len() as u64 == usize_ {
        return Ok(data);
    }
    if data.starts_with(&[0x2B, 0x00, 0xCA, 0xEC]) {
        return crate::lzraven::decode(&data, usize_ as usize);
    }
    if data.starts_with(&[0xfd, b'7', b'z', b'X', b'Z', 0]) {
        let mut out = Vec::with_capacity(usize_ as usize);
        lzma_rs::xz_decompress(&mut &data[..], &mut out).map_err(|e| anyhow!("xz chunk: {e}"))?;
        ensure!(out.len() as u64 == usize_, "xz chunk decoded to {} bytes, header says {usize_}", out.len());
        return Ok(out);
    }
    bail!("pbzm chunk is neither stored, LZRAVEN nor xz")
}

/// Decodes a whole (small) stream into memory, refusing more than `cap` bytes.
fn read_stream(src: &dyn ReadAt, span: Span, cap: u64) -> Result<Vec<u8>> {
    let mut p = Pbzm::open(src, span)?;
    let mut out = Vec::new();
    while let Some((u, data)) = p.next()? {
        ensure!(out.len() as u64 + u <= cap, "stream decodes to more than {cap} bytes");
        out.extend_from_slice(&decode_chunk(u, data)?);
    }
    Ok(out)
}

// ---------------------------------------------------------------------------------------
// Metadata
// ---------------------------------------------------------------------------------------

#[derive(Clone, Debug)]
pub struct Fork {
    pub size: u64,
    pub csize: u64,
    pub first: usize,
    pub count: usize,
    /// Stored length of every 64 KiB chunk.
    pub chunks: Vec<u32>,
}

#[derive(Clone, Debug)]
pub struct Layout {
    pub digest: [u8; 32],
    pub image_size: u64,
    /// `(offset, length)` in the image, in table order (owned by forks).
    pub extents: Vec<(u64, u64)>,
    pub forks: Vec<Fork>,
    /// Image ranges that no extent covers, ascending.
    pub gaps: Vec<(u64, u64)>,
}

impl Layout {
    pub fn fork_bytes(&self) -> u64 {
        self.forks.iter().map(|f| f.size).sum()
    }
    pub fn gap_bytes(&self) -> u64 {
        self.gaps.iter().map(|g| g.1).sum()
    }
    /// Length the literal stream must have.
    pub fn literal_len(&self) -> u64 {
        self.fork_bytes() + self.gap_bytes()
    }
}

struct Cur<'a> {
    d: &'a [u8],
    p: usize,
}

impl<'a> Cur<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        ensure!(self.d.len() - self.p >= n, "metadata truncated at byte {}", self.p);
        let s = &self.d[self.p..self.p + n];
        self.p += n;
        Ok(s)
    }
    fn u64(&mut self) -> Result<u64> {
        Ok(u64::from_le_bytes(self.take(8)?.try_into().unwrap()))
    }
    fn u32(&mut self) -> Result<u32> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }
    fn u8(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }
    fn left(&self) -> usize {
        self.d.len() - self.p
    }
}

pub fn parse_metadata(md: &[u8]) -> Result<Layout> {
    let mut c = Cur { d: md, p: 0 };
    let mut digest = [0u8; 32];
    digest.copy_from_slice(c.take(32)?);
    let image_size = c.u64()?;
    let marker = c.u64()?;
    ensure!(marker == 24, "metadata: unexpected counts marker {marker}");
    let n_ext = c.u64()?;
    let n_fork = c.u64()?;
    ensure!(image_size > 0 && image_size % 512 == 0, "metadata: image size {image_size} is not a positive multiple of 512");
    ensure!(n_ext <= (c.left() / 16) as u64, "metadata: {n_ext} extents do not fit");
    ensure!(n_fork <= (c.left() / 41) as u64, "metadata: {n_fork} forks do not fit");
    let mut extents = Vec::with_capacity(n_ext as usize);
    for _ in 0..n_ext {
        let (off, len) = (c.u64()?, c.u64()?);
        ensure!(len > 0, "metadata: empty extent");
        let end = off.checked_add(len).context("metadata: extent overflows")?;
        ensure!(end <= image_size, "metadata: extent {off:#x}+{len:#x} is past the end of the image");
        extents.push((off, len));
    }
    let mut owned = vec![false; extents.len()];
    let mut forks = Vec::with_capacity(n_fork as usize);
    for fi in 0..n_fork {
        let size = c.u64()?;
        let csize = c.u64()?;
        let kind = c.u64()?;
        let first = c.u64()?;
        let count = c.u64()?;
        let ty = c.u8()?;
        ensure!(kind == FORK_KIND_RSRC, "fork {fi}: unsupported fork kind {kind}");
        ensure!(ty == DECMPFS_LZBITMAP_RSRC, "fork {fi}: unsupported decmpfs type {ty} (only 14 is known)");
        ensure!(size > 0, "fork {fi}: empty file");
        ensure!(count >= 1 && first <= n_ext && count <= n_ext - first, "fork {fi}: extent range {first}+{count} is out of bounds");
        let n_chunks = size.div_ceil(BLOCK as u64);
        ensure!(n_chunks <= (c.left() / 12) as u64, "fork {fi}: {n_chunks} chunks do not fit");
        let table = 4 * (n_chunks + 1);
        let mut expect = table;
        let mut chunks = Vec::with_capacity(n_chunks as usize);
        for ci in 0..n_chunks {
            let off = c.u64()?;
            let len = c.u32()?;
            ensure!(off == expect, "fork {fi} chunk {ci}: offset {off} where {expect} was expected");
            ensure!(len >= 1 && len as usize <= BLOCK + 1, "fork {fi} chunk {ci}: stored length {len} is invalid");
            expect += len as u64;
            chunks.push(len);
        }
        ensure!(expect == csize, "fork {fi}: chunks end at {expect}, compressed size says {csize}");
        ensure!(csize <= u32::MAX as u64, "fork {fi}: compressed size {csize} does not fit the u32 offset table");
        let (first, count) = (first as usize, count as usize);
        let mut cap = 0u64;
        for e in first..first + count {
            ensure!(!owned[e], "fork {fi}: extent {e} is owned twice");
            owned[e] = true;
            cap += extents[e].1;
        }
        ensure!(cap >= csize, "fork {fi}: extents hold {cap} bytes, the compressed fork is {csize}");
        forks.push(Fork { size, csize, first, count, chunks });
    }
    ensure!(owned.iter().all(|&o| o), "metadata: an extent belongs to no fork");
    ensure!(c.left() == 0, "metadata: {} unexpected trailing bytes", c.left());

    let mut order: Vec<(u64, u64)> = extents.clone();
    order.sort_unstable();
    let mut gaps = Vec::new();
    let mut cur = 0u64;
    for &(o, l) in &order {
        ensure!(o >= cur, "metadata: extents overlap at {o:#x}");
        if o > cur {
            gaps.push((cur, o - cur));
        }
        cur = o + l;
    }
    if cur < image_size {
        gaps.push((cur, image_size - cur));
    }
    Ok(Layout { digest, image_size, extents, forks, gaps })
}

/// Header, metadata and controls of a patch, validated: the layout of the image it builds.
pub fn read_layout(patch: &dyn ReadAt) -> Result<Layout> {
    let hdr = parse_header(patch)?;
    let layout = parse_metadata(&read_stream(patch, hdr.meta, MAX_META).context("metadata stream")?)?;
    let ctl = read_stream(patch, hdr.controls, 1 << 20).context("controls stream")?;
    ensure!(parse_controls(&ctl, false)? == layout.literal_len(), "controls and metadata disagree about the literal length");
    Ok(layout)
}

/// Controls: `[u64 a][u64 b]` records. Returns the total literal length. Only full patches
/// (`a == 0`) are understood.
fn parse_controls(ctl: &[u8], have_base: bool) -> Result<u64> {
    ensure!(!ctl.is_empty() && ctl.len() % 16 == 0, "controls: {} bytes is not a whole number of records", ctl.len());
    let mut total = 0u64;
    for r in ctl.chunks_exact(16) {
        let a = u64::from_le_bytes(r[..8].try_into().unwrap());
        let b = u64::from_le_bytes(r[8..].try_into().unwrap());
        if a != 0 {
            if have_base {
                bail!("this patch is a diff against a baseline image, which is not supported yet");
            }
            bail!("this patch needs a baseline image (control with a diff run of {a} bytes) and none was given");
        }
        total = total.checked_add(b).context("controls: length overflows")?;
    }
    Ok(total)
}

// ---------------------------------------------------------------------------------------
// Literal stream: parallel decode, in order
// ---------------------------------------------------------------------------------------

struct Literal<'a> {
    pb: Pbzm<'a>,
    jobs: Sender<(u64, u64, Vec<u8>)>,
    results: Receiver<(u64, Result<Vec<u8>>)>,
    sent: u64,
    next_out: u64,
    pending: BTreeMap<u64, Result<Vec<u8>>>,
    inflight_bytes: u64,
    inflight: u64,
    sizes: BTreeMap<u64, u64>,
    eof: bool,
    cur: Vec<u8>,
    pos: usize,
    total: u64,
}

impl<'a> Literal<'a> {
    fn new(pb: Pbzm<'a>, jobs: Sender<(u64, u64, Vec<u8>)>, results: Receiver<(u64, Result<Vec<u8>>)>) -> Self {
        Literal { pb, jobs, results, sent: 0, next_out: 0, pending: BTreeMap::new(), inflight_bytes: 0, inflight: 0, sizes: BTreeMap::new(), eof: false, cur: Vec::new(), pos: 0, total: 0 }
    }

    /// Queues chunks for decoding while the byte budget allows.
    fn pump(&mut self) -> Result<()> {
        while !self.eof && (self.inflight == 0 || self.inflight_bytes < LITERAL_BUDGET) {
            match self.pb.next()? {
                None => self.eof = true,
                Some((u, data)) => {
                    self.jobs.send((self.sent, u, data)).map_err(|_| anyhow!("decoder threads are gone"))?;
                    self.sizes.insert(self.sent, u);
                    self.sent += 1;
                    self.inflight += 1;
                    self.inflight_bytes += u;
                }
            }
        }
        Ok(())
    }

    /// Makes `cur` hold unread bytes; false at the end of the stream.
    fn refill(&mut self) -> Result<bool> {
        loop {
            self.pump()?;
            if let Some(r) = self.pending.remove(&self.next_out) {
                let u = self.sizes.remove(&self.next_out).unwrap_or(0);
                self.next_out += 1;
                self.inflight -= 1;
                self.inflight_bytes -= u;
                self.cur = r.context("literal stream")?;
                self.pos = 0;
                if self.cur.is_empty() {
                    continue;
                }
                return Ok(true);
            }
            if self.inflight == 0 {
                return Ok(false);
            }
            let (seq, r) = self.results.recv().map_err(|_| anyhow!("decoder threads are gone"))?;
            self.pending.insert(seq, r);
        }
    }

    /// Fills `buf` completely, or fails when the stream is too short.
    fn read_exact(&mut self, mut buf: &mut [u8]) -> Result<()> {
        while !buf.is_empty() {
            if self.pos >= self.cur.len() && !self.refill()? {
                bail!("literal stream ends {} bytes early", buf.len());
            }
            let n = buf.len().min(self.cur.len() - self.pos);
            buf[..n].copy_from_slice(&self.cur[self.pos..self.pos + n]);
            self.pos += n;
            self.total += n as u64;
            buf = &mut buf[n..];
        }
        Ok(())
    }

    /// True when nothing is left (no more bytes, no more chunks).
    fn at_end(&mut self) -> Result<bool> {
        Ok(self.pos >= self.cur.len() && !self.refill()?)
    }
}

// ---------------------------------------------------------------------------------------
// Encoders
// ---------------------------------------------------------------------------------------

#[cfg(target_os = "macos")]
mod sys {
    use std::os::raw::{c_int, c_void};
    #[link(name = "compression")]
    extern "C" {
        fn compression_encode_buffer(dst: *mut u8, dst_size: usize, src: *const u8, src_size: usize, scratch: *mut c_void, algorithm: c_int) -> usize;
        fn compression_encode_scratch_buffer_size(algorithm: c_int) -> usize;
    }
    /// libcompression's LZBITMAP, the flavour whose output starts `ZBM\x09`.
    const ALGO: c_int = 0x702;

    pub struct Scratch(Vec<u8>);

    pub fn scratch() -> Scratch {
        let n = unsafe { compression_encode_scratch_buffer_size(ALGO) };
        Scratch(vec![0u8; n.max(1)])
    }

    /// `None` when the library cannot encode (0 bytes out).
    pub fn encode(s: &mut Scratch, src: &[u8]) -> Option<Vec<u8>> {
        let mut dst = vec![0u8; src.len() + src.len() / 8 + 4096];
        let n = unsafe { compression_encode_buffer(dst.as_mut_ptr(), dst.len(), src.as_ptr(), src.len(), s.0.as_mut_ptr() as *mut c_void, ALGO) };
        if n == 0 || n > dst.len() {
            return None;
        }
        dst.truncate(n);
        Some(dst)
    }

    pub fn available() -> bool {
        let mut s = scratch();
        let probe: Vec<u8> = (0..4096u32).map(|i| (i % 251) as u8).collect();
        match encode(&mut s, &probe) {
            Some(e) => e.starts_with(b"ZBM\x09"),
            None => false,
        }
    }
}

#[cfg(not(target_os = "macos"))]
mod sys {
    pub struct Scratch;
    pub fn scratch() -> Scratch {
        Scratch
    }
    pub fn encode(_: &mut Scratch, _: &[u8]) -> Option<Vec<u8>> {
        None
    }
    pub fn available() -> bool {
        false
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Resolved {
    System,
    Portable,
}

fn resolve(e: Encoder) -> Result<Resolved> {
    Ok(match e {
        Encoder::Portable => Resolved::Portable,
        Encoder::System => {
            ensure!(sys::available(), "the system LZBITMAP encoder (libcompression 0x702) is not available here");
            Resolved::System
        }
        Encoder::Auto => {
            if sys::available() {
                Resolved::System
            } else {
                Resolved::Portable
            }
        }
    })
}

/// Stored length Apple's writer gives an encoding of `e` bytes.
fn stored_len(e: usize) -> usize {
    e + (e >> 6) + 32
}

/// One 64 KiB (or shorter, last) block of a fork.
///
/// System encoder: `want` bytes of chunk, the encoder's output zero padded, or `0xff` + data when
/// the recorded length says it was stored. Portable encoder: the shortest chunk it can make (not
/// padded), which `want` only steers: when the first, fast, pass does not fit the recorded slot a
/// stronger search runs. Returns the chunk and the length the system encoder itself produced (0
/// for a stored block or the portable encoder).
fn encode_block(kind: Resolved, scratch: &mut sys::Scratch, src: &[u8], want: usize) -> Result<(Vec<u8>, usize)> {
    if want == src.len() + 1 {
        return Ok((raw_chunk(src), 0));
    }
    if kind == Resolved::Portable {
        // The patch gives every chunk the room Apple's encoder needed, so a chunk that does not
        // fit it is worth more search.
        let mut e = lzbitmap::encode_effort(src, lzbitmap::EFFORTS[0]);
        for effort in &lzbitmap::EFFORTS[1..] {
            if e.len() <= want {
                break;
            }
            let better = lzbitmap::encode_effort(src, *effort);
            if better.len() < e.len() {
                e = better;
            }
        }
        if e.len() > src.len() {
            return Ok((raw_chunk(src), 0));
        }
        return Ok((e, 0));
    }
    let mut e = sys::encode(scratch, src).context("system encoder failed")?;
    let elen = e.len();
    ensure!(elen <= want, "a {} byte block encodes to {elen} bytes but the patch gives it {want}", src.len());
    e.resize(want, 0);
    Ok((e, elen))
}

/// A chunk that is not compressed: `0xff` and the data.
fn raw_chunk(src: &[u8]) -> Vec<u8> {
    let mut v = Vec::with_capacity(src.len() + 1);
    v.push(0xff);
    v.extend_from_slice(src);
    v
}

// ---------------------------------------------------------------------------------------
// Writing
// ---------------------------------------------------------------------------------------

/// Writer over the extents of one fork: the fork stream is laid over them in order.
struct ForkSink<'a> {
    out: &'a mut File,
    extents: &'a [(u64, u64)],
}

impl ForkSink<'_> {
    /// Writes `data` at `pos` of the fork stream.
    fn write_at(&mut self, mut pos: u64, mut data: &[u8]) -> Result<()> {
        let mut base = 0u64;
        for &(off, len) in self.extents {
            let end = base + len;
            while !data.is_empty() && pos >= base && pos < end {
                let n = ((end - pos) as usize).min(data.len());
                self.out.seek(SeekFrom::Start(off + (pos - base)))?;
                self.out.write_all(&data[..n])?;
                pos += n as u64;
                data = &data[n..];
            }
            if data.is_empty() {
                return Ok(());
            }
            base = end;
        }
        ensure!(data.is_empty(), "fork data runs past its extents");
        Ok(())
    }
}

/// Writes `buf` at `off`, leaving 4 KiB runs of zeros as holes. Returns the hole bytes.
fn write_sparse(out: &mut File, off: u64, buf: &[u8]) -> Result<u64> {
    const PAGE: usize = 4096;
    let mut holes = 0u64;
    let mut start: Option<usize> = None;
    let mut i = 0;
    while i < buf.len() {
        let end = (i + PAGE).min(buf.len());
        let zero = buf[i..end].iter().all(|&b| b == 0);
        match (zero, start) {
            (false, None) => start = Some(i),
            (true, Some(s)) => {
                out.seek(SeekFrom::Start(off + s as u64))?;
                out.write_all(&buf[s..i])?;
                start = None;
                holes += (end - i) as u64;
            }
            (true, None) => holes += (end - i) as u64,
            (false, Some(_)) => {}
        }
        i = end;
    }
    if let Some(s) = start {
        out.seek(SeekFrom::Start(off + s as u64))?;
        out.write_all(&buf[s..])?;
    }
    Ok(holes)
}

fn encode_batch(kind: Resolved, threads: usize, blocks: &[(&[u8], usize)]) -> Result<Vec<(Vec<u8>, usize)>> {
    let n = threads.min(blocks.len()).max(1);
    let mut slots: Vec<Option<Result<(Vec<u8>, usize)>>> = (0..blocks.len()).map(|_| None).collect();
    thread::scope(|s| {
        let handles: Vec<_> = (0..n)
            .map(|t| {
                s.spawn(move || {
                    let mut scratch = sys::scratch();
                    let mut done = Vec::new();
                    let mut i = t;
                    while i < blocks.len() {
                        done.push((i, encode_block(kind, &mut scratch, blocks[i].0, blocks[i].1)));
                        i += n;
                    }
                    done
                })
            })
            .collect();
        for h in handles {
            match h.join() {
                Ok(done) => {
                    for (i, r) in done {
                        slots[i] = Some(r);
                    }
                }
                Err(_) => return Err(anyhow!("an encoder thread panicked")),
            }
        }
        Ok(())
    })?;
    slots.into_iter().map(|s| s.unwrap_or_else(|| Err(anyhow!("block missing")))).collect()
}

fn digest_file(out: &mut File, len: u64, progress: &mut dyn FnMut(u64, u64)) -> Result<[u8; 32]> {
    out.seek(SeekFrom::Start(0))?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 8 << 20];
    let mut done = 0u64;
    while done < len {
        let n = buf.len().min((len - done) as usize);
        out.read_exact(&mut buf[..n])?;
        h.update(&buf[..n]);
        done += n as u64;
        progress(done, len);
    }
    Ok(h.finalize().into())
}

// ---------------------------------------------------------------------------------------
// Apply
// ---------------------------------------------------------------------------------------

/// Applies a full RIDIFF10 patch and writes the image to `out` (truncated first). `progress` is
/// called with (literal bytes consumed, literal bytes total), then (bytes hashed, image size)
/// while the digest is checked.
pub fn apply(patch: &dyn ReadAt, base: Option<&dyn ReadAt>, out: &mut File, progress: &mut dyn FnMut(u64, u64)) -> Result<Report> {
    apply_with(patch, base, out, progress, &Options::default())
}

pub fn apply_with(patch: &dyn ReadAt, base: Option<&dyn ReadAt>, out: &mut File, progress: &mut dyn FnMut(u64, u64), opts: &Options) -> Result<Report> {
    let hdr = parse_header(patch)?;
    let layout = parse_metadata(&read_stream(patch, hdr.meta, MAX_META).context("metadata stream")?)?;
    let ctl = read_stream(patch, hdr.controls, 1 << 20).context("controls stream")?;
    let literal_total = parse_controls(&ctl, base.is_some())?;
    ensure!(literal_total == layout.literal_len(), "controls say {literal_total} literal bytes, the metadata needs {}", layout.literal_len());
    let kind = resolve(opts.encoder)?;
    let threads = if opts.threads == 0 { thread::available_parallelism().map(|n| n.get()).unwrap_or(4) } else { opts.threads };

    out.set_len(0)?;
    crate::sparse::mark(out)?;
    out.set_len(layout.image_size)?;

    let mut report = Report {
        image_size: layout.image_size,
        forks: layout.forks.len() as u64,
        extents: layout.extents.len() as u64,
        plain_bytes: layout.gap_bytes(),
        literal_bytes: literal_total,
        encoder: if kind == Resolved::System { "system" } else { "portable" },
        digest: layout.digest,
        ..Report::default()
    };

    let (job_tx, job_rx) = channel::<(u64, u64, Vec<u8>)>();
    let (res_tx, res_rx) = channel::<(u64, Result<Vec<u8>>)>();
    let jobs_rx = Mutex::new(job_rx);
    let jobs_rx = &jobs_rx;

    let pb = Pbzm::open(patch, hdr.literal)?;
    thread::scope(|s| -> Result<()> {
        for _ in 0..threads {
            let res_tx = res_tx.clone();
            s.spawn(move || loop {
                let job = match jobs_rx.lock().map(|rx| rx.recv()) {
                    Ok(Ok(j)) => j,
                    _ => return,
                };
                let (seq, u, data) = job;
                if res_tx.send((seq, decode_chunk(u, data))).is_err() {
                    return;
                }
            });
        }
        drop(res_tx);
        let mut lit = Literal::new(pb, job_tx, res_rx);
        let r = run(&layout, &mut lit, out, kind, threads, &mut report, progress);
        // Dropping the sender ends the workers whatever happened.
        drop(lit);
        r
    })?;

    out.flush()?;
    if opts.verify_digest && kind == Resolved::System {
        let size = layout.image_size;
        let d = digest_file(out, size, &mut |a, b| progress(a, b))?;
        report.actual_digest = Some(d);
        report.digest_ok = Some(d == layout.digest);
    }
    Ok(report)
}

#[allow(clippy::too_many_arguments)]
fn run(layout: &Layout, lit: &mut Literal, out: &mut File, kind: Resolved, threads: usize, report: &mut Report, progress: &mut dyn FnMut(u64, u64)) -> Result<()> {
    let total = layout.literal_len();
    progress(0, total);
    let mut data = vec![0u8; BATCH_BLOCKS * BLOCK];
    let portable = kind == Resolved::Portable;
    for (fi, f) in layout.forks.iter().enumerate() {
        let exts = &layout.extents[f.first..f.first + f.count];
        let mut sink = ForkSink { out, extents: exts };
        let table_len = 4 * (f.chunks.len() as u64 + 1);
        // Where the next chunk goes, and (portable) the offset of every chunk.
        let mut pos = table_len;
        let mut offsets: Vec<u32> = Vec::with_capacity(f.chunks.len() + 1);
        offsets.push(table_len as u32);
        if !portable {
            // The offset table first: every chunk's place is already known from the patch.
            let mut table = Vec::with_capacity(table_len as usize);
            let mut off = table_len as u32;
            table.extend_from_slice(&off.to_le_bytes());
            for &l in &f.chunks {
                off += l;
                table.extend_from_slice(&off.to_le_bytes());
            }
            sink.write_at(0, &table).with_context(|| format!("fork {fi}"))?;
            report.fork_bytes += table_len;
        }

        let mut remaining = f.size;
        let mut ci = 0usize;
        let mut last_raw = false;
        while ci < f.chunks.len() {
            let nb = (f.chunks.len() - ci).min(BATCH_BLOCKS);
            let bytes = ((nb * BLOCK) as u64).min(remaining) as usize;
            lit.read_exact(&mut data[..bytes]).with_context(|| format!("fork {fi}"))?;
            remaining -= bytes as u64;
            let blocks: Vec<(&[u8], usize)> = (0..nb).map(|b| (&data[b * BLOCK..bytes.min((b + 1) * BLOCK)], f.chunks[ci + b] as usize)).collect();
            let enc = encode_batch(kind, threads, &blocks).with_context(|| format!("fork {fi} chunk {ci}"))?;
            for (b, (e, elen)) in enc.iter().enumerate() {
                if !portable && *elen != 0 && stored_len(*elen) != e.len() {
                    report.size_mismatches += 1;
                    if report.mismatch_samples.len() < 16 {
                        report.mismatch_samples.push((fi, ci + b, blocks[b].0.len(), *elen, e.len()));
                    }
                }
                sink.write_at(pos, e).with_context(|| format!("fork {fi}"))?;
                pos += e.len() as u64;
                report.fork_bytes += e.len() as u64;
                if portable {
                    ensure!(
                        pos <= f.csize,
                        "fork {fi}: the portable encoder needs more than the {} bytes the patch leaves for this fork (at chunk {} of {})",
                        f.csize,
                        ci + b,
                        f.chunks.len()
                    );
                    offsets.push(pos as u32);
                    last_raw = e.first() == Some(&0xff);
                }
            }
            report.chunks += nb as u64;
            ci += nb;
            progress(lit.total, total);
        }
        ensure!(remaining == 0, "fork {fi}: {remaining} bytes unaccounted for");
        if portable {
            // Like Apple's, the table ends at the fork's size: the last chunk is padded (the zeros
            // are already in the file), unless it is stored, whose length says what it is.
            if !last_raw {
                if let Some(l) = offsets.last_mut() {
                    *l = f.csize as u32;
                }
            }
            let mut table = Vec::with_capacity(table_len as usize);
            for o in &offsets {
                table.extend_from_slice(&o.to_le_bytes());
            }
            sink.write_at(0, &table).with_context(|| format!("fork {fi}"))?;
            report.fork_bytes += table_len;
        }
    }
    write_gaps(layout, lit, out, report, progress)
}

/// The bytes no extent covers: the rest of the literal stream, in ascending image offset.
fn write_gaps(layout: &Layout, lit: &mut Literal, out: &mut File, report: &mut Report, progress: &mut dyn FnMut(u64, u64)) -> Result<()> {
    let total = layout.literal_len();
    let mut buf = vec![0u8; 8 << 20];
    for &(goff, glen) in &layout.gaps {
        let mut done = 0u64;
        while done < glen {
            let n = buf.len().min((glen - done) as usize);
            lit.read_exact(&mut buf[..n]).context("plain region")?;
            report.sparse_bytes += write_sparse(out, goff + done, &buf[..n])?;
            done += n as u64;
            progress(lit.total, total);
        }
    }
    ensure!(lit.at_end()?, "literal stream has data left over");
    ensure!(lit.total == total, "consumed {} literal bytes, expected {total}", lit.total);
    Ok(())
}

// ---------------------------------------------------------------------------------------
// Without the forks: a skeleton image plus the file contents straight from the patch
// ---------------------------------------------------------------------------------------
//
// Extracting files out of a cryptex does not need the compressed forks at all: the patch holds
// every fork's uncompressed contents already, and rebuilding the image would LZBITMAP-encode
// them only for the tree walk to decode them again. [`apply_skeleton`] writes everything but the
// forks (APFS metadata and uncompressed data, the extents stay holes) and [`ForkData`] serves a
// fork's contents from the literal stream by the image offset of its first extent.

/// One pbzm chunk of the literal stream.
#[derive(Clone, Copy, Debug)]
struct LitChunk {
    /// Where its decoded bytes start in the stream.
    lit: u64,
    /// Decoded length.
    len: u64,
    /// Offset of its 16 byte header in the patch.
    head: u64,
    /// Stored payload length.
    stored: u64,
}

/// Walks the chunk headers of a stream without decoding anything.
fn index_stream(patch: &dyn ReadAt, span: Span) -> Result<Vec<LitChunk>> {
    let head = patch.read_vec(span.start, 12).context("pbzm header")?;
    ensure!(&head[..4] == b"pbzm" || &head[..4] == b"pbzx", "stream is not a pbzm container");
    let (mut pos, mut lit) = (span.start + 12, 0u64);
    let mut out = Vec::new();
    while pos < span.end {
        ensure!(span.end - pos >= 16, "pbzm chunk header truncated");
        let h = patch.read_vec(pos, 16).context("pbzm chunk header")?;
        let len = u64::from_be_bytes(h[..8].try_into().unwrap());
        let stored = u64::from_be_bytes(h[8..].try_into().unwrap());
        ensure!(len <= MAX_PBZM_CHUNK && stored <= MAX_PBZM_CHUNK + 4096, "pbzm chunk sizes {len}/{stored} are implausible");
        ensure!(stored <= span.end - pos - 16, "pbzm chunk runs past the end of its stream");
        out.push(LitChunk { lit, len, head: pos, stored });
        lit += len;
        pos += 16 + stored;
    }
    Ok(out)
}

/// Header, layout and literal chunk index of a full patch, checked against each other.
/// One chunk of a patch's literal stream as a [`crate::chunkindex`] file gives it: no walk over the chunk headers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KnownChunk {
    /// Offset of its 16 byte header in the patch.
    pub head: u64,
    pub stored: u64,
    /// Decoded length.
    pub len: u64,
    pub sha256: [u8; 32],
    /// False when nothing that is installed comes from it: such a chunk may not be there at all.
    pub need: bool,
}

/// The chunk table from `known` when it fits this patch's literal stream (first and last chunk where the stream
/// says, every length adding up); None when it does not (another patch: walk the headers instead).
fn from_index(span: Span, known: &[KnownChunk]) -> Option<Vec<LitChunk>> {
    let first = known.first()?;
    let last = known.last()?;
    if first.head != span.start + 12 || last.head + 16 + last.stored != span.end {
        return None;
    }
    let mut out = Vec::with_capacity(known.len());
    let (mut lit, mut pos) = (0u64, span.start + 12);
    for k in known {
        if k.head != pos || k.len > MAX_PBZM_CHUNK || k.stored > MAX_PBZM_CHUNK + 4096 {
            return None;
        }
        out.push(LitChunk { lit, len: k.len, head: k.head, stored: k.stored });
        lit += k.len;
        pos += 16 + k.stored;
    }
    Some(out)
}

/// Every chunk of a patch's literal stream with the SHA-256 of its stored bytes (reads the whole stream: for
/// making a chunk index).
pub fn walk_chunks(patch: &dyn ReadAt) -> Result<Vec<KnownChunk>> {
    let hdr = parse_header(patch)?;
    let chunks = index_stream(patch, hdr.literal).context("literal stream")?;
    chunks
        .iter()
        .map(|c| {
            let d = patch.read_vec(c.head + 16, c.stored as usize)?;
            Ok(KnownChunk { head: c.head, stored: c.stored, len: c.len, sha256: Sha256::digest(&d).into(), need: true })
        })
        .collect()
}

fn open_full_with(patch: &dyn ReadAt, known: Option<&[KnownChunk]>) -> Result<(Header, Layout, Vec<LitChunk>)> {
    let hdr = parse_header(patch)?;
    let layout = parse_metadata(&read_stream(patch, hdr.meta, MAX_META).context("metadata stream")?)?;
    let ctl = read_stream(patch, hdr.controls, 1 << 20).context("controls stream")?;
    let literal_total = parse_controls(&ctl, false)?;
    ensure!(literal_total == layout.literal_len(), "controls say {literal_total} literal bytes, the metadata needs {}", layout.literal_len());
    let indexed = known.and_then(|k| from_index(hdr.literal, k)).filter(|c| c.last().map_or(0, |c| c.lit + c.len) == literal_total);
    if known.is_some() && indexed.is_none() {
        eprintln!("the chunk index does not fit this patch: walking its chunk headers instead");
    }
    let chunks = match indexed {
        Some(c) => c,
        None => index_stream(patch, hdr.literal).context("literal stream")?,
    };
    let indexed = chunks.last().map_or(0, |c| c.lit + c.len);
    ensure!(indexed == literal_total, "the literal stream holds {indexed} bytes, the metadata needs {literal_total}");
    Ok((hdr, layout, chunks))
}

/// Writes the image of a full patch without its compressed forks: every byte no extent covers is
/// written, the extents are left as holes. The result is not a usable image on its own, only
/// together with the [`ForkData`] of the same patch. No encoder runs; the fork part of the
/// literal stream is skipped chunk by chunk without being decoded.
pub fn apply_skeleton(patch: &dyn ReadAt, out: &mut File, progress: &mut dyn FnMut(u64, u64), threads: usize) -> Result<Report> {
    apply_skeleton_with(patch, None, out, progress, threads)
}

/// [`apply_skeleton`] with the chunk table of a chunk index (see [`ForkData::open_with`]).
pub fn apply_skeleton_with(patch: &dyn ReadAt, known: Option<&[KnownChunk]>, out: &mut File, progress: &mut dyn FnMut(u64, u64), threads: usize) -> Result<Report> {
    let (hdr, layout, chunks) = open_full_with(patch, known)?;
    let threads = if threads == 0 { thread::available_parallelism().map(|n| n.get()).unwrap_or(4) } else { threads };
    out.set_len(0)?;
    out.set_len(layout.image_size)?;
    let mut report = Report {
        image_size: layout.image_size,
        forks: layout.forks.len() as u64,
        extents: layout.extents.len() as u64,
        plain_bytes: layout.gap_bytes(),
        literal_bytes: layout.literal_len(),
        encoder: "none",
        digest: layout.digest,
        ..Report::default()
    };
    // The gaps start right after the forks, usually inside a chunk.
    let skip = layout.fork_bytes();
    let start = chunks.partition_point(|c| c.lit + c.len <= skip);
    let (head, from) = match chunks.get(start) {
        Some(c) => (c.head, c.lit),
        None => (hdr.literal.end, layout.literal_len()),
    };

    let (job_tx, job_rx) = channel::<(u64, u64, Vec<u8>)>();
    let (res_tx, res_rx) = channel::<(u64, Result<Vec<u8>>)>();
    let jobs_rx = Mutex::new(job_rx);
    let jobs_rx = &jobs_rx;
    let pb = Pbzm { src: patch, pos: head, end: hdr.literal.end };
    thread::scope(|s| -> Result<()> {
        for _ in 0..threads {
            let res_tx = res_tx.clone();
            s.spawn(move || loop {
                let job = match jobs_rx.lock().map(|rx| rx.recv()) {
                    Ok(Ok(j)) => j,
                    _ => return,
                };
                let (seq, u, data) = job;
                if res_tx.send((seq, decode_chunk(u, data))).is_err() {
                    return;
                }
            });
        }
        drop(res_tx);
        let mut lit = Literal::new(pb, job_tx, res_rx);
        lit.total = from;
        let r = (|| -> Result<()> {
            let mut sink = vec![0u8; (skip - from) as usize];
            lit.read_exact(&mut sink).context("fork contents before the plain region")?;
            write_gaps(&layout, &mut lit, out, &mut report, progress)
        })();
        drop(lit);
        r
    })?;
    out.flush()?;
    Ok(report)
}

/// A fork the skeleton image left out.
#[derive(Clone, Debug)]
pub struct ForkEntry {
    /// Uncompressed size of the file.
    pub size: u64,
    /// Size of the compressed fork stream (what the resource fork's length is in the image).
    pub csize: u64,
    /// `(image offset, length)` of the fork's extents, in fork order.
    pub extents: Vec<(u64, u64)>,
    /// Where the file's contents start in the literal stream.
    pub literal: u64,
}

/// The uncompressed contents of every fork of a patch, read from its literal stream.
pub struct ForkData {
    patch: Box<dyn ReadAt>,
    chunks: Vec<LitChunk>,
    forks: Vec<ForkEntry>,
    /// Image offset of a fork's first extent -> index in `forks`.
    by_start: std::collections::HashMap<u64, usize>,
    /// Every extent, ascending, for overlap checks.
    sorted: Vec<(u64, u64)>,
    pub digest: [u8; 32],
    /// SHA-256 of every chunk's stored bytes, from a chunk index.
    sums: Option<Vec<[u8; 32]>>,
    /// With an index: the chunks nothing that is installed comes from.
    spare: Vec<bool>,
    ahead: std::cell::RefCell<Readahead>,
    /// Recently used chunks (index, bytes), newest last: small files share chunks.
    recent: std::cell::RefCell<Vec<(usize, std::rc::Rc<Vec<u8>>)>>,
    /// Chunks decoded, and fork bytes served (to show what the random access costs).
    pub decoded_chunks: std::cell::Cell<u64>,
    pub decoded_bytes: std::cell::Cell<u64>,
    pub served_bytes: std::cell::Cell<u64>,
}

/// Decoded chunks kept for files that share one.
const RECENT_CHUNKS: usize = 8;
/// Chunks decoded ahead of the reader, per worker thread.
const AHEAD_PER_THREAD: usize = 3;

/// Decodes the literal stream ahead of the reader on worker threads. The tree walk asks for the
/// forks almost in literal order (the 26C62 cryptexes decode 0.4 to 2% more than they serve), so
/// decoding the chunks after the one asked for keeps every worker busy while the walk writes.
/// The patch is read on the caller's thread; the workers only decode.
struct Readahead {
    jobs: Option<Sender<(usize, u64, Vec<u8>)>>,
    results: Receiver<(usize, Result<Vec<u8>>)>,
    workers: Vec<thread::JoinHandle<()>>,
    window: usize,
    /// Next chunk to queue.
    next: usize,
    inflight: std::collections::BTreeSet<usize>,
    ready: BTreeMap<usize, Result<Vec<u8>>>,
}

impl Readahead {
    fn new(threads: usize) -> Readahead {
        let (job_tx, job_rx) = channel::<(usize, u64, Vec<u8>)>();
        let (res_tx, res_rx) = channel();
        let job_rx = std::sync::Arc::new(Mutex::new(job_rx));
        let workers = (0..threads)
            .map(|_| {
                let (job_rx, res_tx) = (job_rx.clone(), res_tx.clone());
                thread::spawn(move || loop {
                    let job = match job_rx.lock().map(|rx| rx.recv()) {
                        Ok(Ok(j)) => j,
                        _ => return,
                    };
                    let (i, u, data) = job;
                    if res_tx.send((i, decode_chunk(u, data))).is_err() {
                        return;
                    }
                })
            })
            .collect();
        Readahead { jobs: Some(job_tx), results: res_rx, workers, window: threads * AHEAD_PER_THREAD, next: 0, inflight: Default::default(), ready: BTreeMap::new() }
    }
}

impl Drop for ForkData {
    fn drop(&mut self) {
        let a = self.ahead.get_mut();
        a.jobs = None;
        for w in a.workers.drain(..) {
            let _ = w.join();
        }
    }
}

impl ForkData {
    pub fn open(patch: Box<dyn ReadAt>, threads: usize) -> Result<Self> {
        Self::open_with(patch, None, threads)
    }

    /// With a chunk index the literal stream's ~16,000 chunk headers are not walked one by one (over the network
    /// that read the whole patch), and every chunk read is checked against the index: its header must say what
    /// the index says and its bytes must have the index's SHA-256.
    pub fn open_with(patch: Box<dyn ReadAt>, known: Option<&[KnownChunk]>, threads: usize) -> Result<Self> {
        let (hdr, layout, chunks) = open_full_with(&*patch, known)?;
        let fits = known.filter(|k| from_index(hdr.literal, k).is_some());
        let sums = fits.map(|k| k.iter().map(|c| c.sha256).collect());
        let spare = fits.map_or_else(Vec::new, |k| k.iter().map(|c| !c.need).collect());
        let threads = if threads == 0 { thread::available_parallelism().map(|n| n.get()).unwrap_or(4) } else { threads };
        let mut forks = Vec::with_capacity(layout.forks.len());
        let mut by_start = std::collections::HashMap::with_capacity(layout.forks.len());
        let mut lit = 0u64;
        for (i, f) in layout.forks.iter().enumerate() {
            let extents = layout.extents[f.first..f.first + f.count].to_vec();
            ensure!(by_start.insert(extents[0].0, i).is_none(), "two forks start at image offset {:#x}", extents[0].0);
            forks.push(ForkEntry { size: f.size, csize: f.csize, extents, literal: lit });
            lit += f.size;
        }
        let mut sorted = layout.extents.clone();
        sorted.sort_unstable();
        Ok(ForkData {
            patch,
            chunks,
            forks,
            by_start,
            sorted,
            digest: layout.digest,
            sums,
            spare,
            ahead: std::cell::RefCell::new(Readahead::new(threads.max(1))),
            recent: Default::default(),
            decoded_chunks: Default::default(),
            decoded_bytes: Default::default(),
            served_bytes: Default::default(),
        })
    }

    pub fn forks(&self) -> &[ForkEntry] {
        &self.forks
    }

    /// The fork whose first extent starts at image offset `at`.
    pub fn fork_at(&self, at: u64) -> Option<&ForkEntry> {
        self.by_start.get(&at).map(|&i| &self.forks[i])
    }

    /// True when `[at, at + len)` touches any fork extent (bytes the skeleton does not have).
    pub fn overlaps(&self, at: u64, len: u64) -> bool {
        let i = self.sorted.partition_point(|&(o, l)| o + l <= at);
        self.sorted.get(i).is_some_and(|&(o, _)| o < at.saturating_add(len))
    }

    fn read_payload(&self, i: usize) -> Result<(u64, Vec<u8>)> {
        let c = self.chunks[i];
        let Some(sums) = &self.sums else {
            return Ok((c.len, self.patch.read_vec(c.head + 16, c.stored as usize).context("literal chunk payload")?));
        };
        // header and payload in one read: the index must describe this very chunk
        let d = self.patch.read_vec(c.head, 16 + c.stored as usize).context("literal chunk")?;
        let (len, stored) = (u64::from_be_bytes(d[..8].try_into().unwrap()), u64::from_be_bytes(d[8..16].try_into().unwrap()));
        ensure!(len == c.len && stored == c.stored, "literal chunk {i}: the patch says {len}/{stored} bytes, the chunk index {}/{}", c.len, c.stored);
        ensure!(sha2::Sha256::digest(&d[16..])[..] == sums[i][..], "literal chunk {i} does not match the chunk index's SHA-256");
        Ok((c.len, d[16..].to_vec()))
    }

    fn count(&self, r: &Result<Vec<u8>>) {
        if let Ok(d) = r {
            self.decoded_chunks.set(self.decoded_chunks.get() + 1);
            self.decoded_bytes.set(self.decoded_bytes.get() + d.len() as u64);
        }
    }

    /// A decoded chunk, checked against its header.
    fn checked(&self, i: usize, r: Result<Vec<u8>>) -> Result<std::rc::Rc<Vec<u8>>> {
        let d = r.context("literal stream")?;
        ensure!(d.len() as u64 == self.chunks[i].len, "literal chunk {i} decoded to {} bytes, its header says {}", d.len(), self.chunks[i].len);
        Ok(std::rc::Rc::new(d))
    }

    /// Chunk `i` decoded: from the recent ones, the read-ahead, or here and now when the walk
    /// went back to a chunk the read-ahead has passed.
    fn chunk(&self, i: usize) -> Result<std::rc::Rc<Vec<u8>>> {
        {
            let mut recent = self.recent.borrow_mut();
            if let Some(p) = recent.iter().position(|(k, _)| *k == i) {
                let hit = recent.remove(p);
                let d = hit.1.clone();
                recent.push(hit);
                return Ok(d);
            }
        }
        let mut a = self.ahead.borrow_mut();
        let behind = i < a.next && !a.inflight.contains(&i) && !a.ready.contains_key(&i);
        let d = if behind {
            let (u, data) = self.read_payload(i)?;
            let r = decode_chunk(u, data);
            self.count(&r);
            self.checked(i, r)?
        } else {
            // skip ahead to `i` (chunks in between are not wanted)
            a.next = a.next.max(i);
            let r = loop {
                if let Some(r) = a.ready.remove(&i) {
                    break r;
                }
                // keep the window full; `i` goes out as soon as there is room
                while a.inflight.len() < a.window && a.next < self.chunks.len() {
                    let k = a.next;
                    // Only a guess at what comes next. A chunk nobody needs may be missing (a copy on a USB drive holds
                    // the needed ones only), so it is not read ahead; and a guess that cannot be read is no failure.
                    // Either is read when it is really asked for, as a chunk the read-ahead has passed.
                    if k != i && self.spare.get(k) == Some(&true) {
                        a.next += 1;
                        continue;
                    }
                    let (u, data) = match self.read_payload(k) {
                        Ok(d) => d,
                        Err(e) if k == i => return Err(e),
                        Err(_) => {
                            a.next += 1;
                            break;
                        }
                    };
                    a.jobs.as_ref().context("decoder threads are gone")?.send((k, u, data)).map_err(|_| anyhow!("decoder threads are gone"))?;
                    a.inflight.insert(k);
                    a.next += 1;
                }
                let (k, r) = a.results.recv().map_err(|_| anyhow!("decoder threads are gone"))?;
                self.count(&r);
                a.inflight.remove(&k);
                a.ready.insert(k, r);
            };
            // what was decoded for chunks before `i` will not be asked for in order any more
            a.ready = a.ready.split_off(&i);
            self.checked(i, r)?
        };
        let mut recent = self.recent.borrow_mut();
        if recent.len() >= RECENT_CHUNKS {
            recent.remove(0);
        }
        recent.push((i, d.clone()));
        Ok(d)
    }

    /// Writes `len` bytes of the literal stream from `off`.
    fn write_literal(&self, off: u64, len: u64, out: &mut dyn Write) -> Result<()> {
        let end = off.checked_add(len).context("literal range overflows")?;
        ensure!(end <= self.chunks.last().map_or(0, |c| c.lit + c.len), "literal range {off}+{len} is past the end of the stream");
        let mut i = self.chunks.partition_point(|c| c.lit + c.len <= off);
        let mut pos = off;
        while pos < end {
            let c = self.chunks[i];
            let d = self.chunk(i)?;
            let a = (pos - c.lit) as usize;
            let b = ((end - c.lit) as usize).min(d.len());
            out.write_all(&d[a..b])?;
            pos = c.lit + b as u64;
            i += 1;
        }
        Ok(())
    }

    /// Writes the uncompressed contents of the fork that starts at image offset `at`.
    pub fn write_fork(&self, at: u64, out: &mut dyn Write) -> Result<u64> {
        let f = self.fork_at(at).with_context(|| format!("no fork starts at image offset {at:#x}"))?;
        self.write_literal(f.literal, f.size, out)?;
        self.served_bytes.set(self.served_bytes.get() + f.size);
        Ok(f.size)
    }
}

impl crate::apfs::ExternalForks for ForkData {
    fn fork_at(&self, at: u64) -> Option<(u64, u64, &[(u64, u64)])> {
        ForkData::fork_at(self, at).map(|f| (f.size, f.csize, &f.extents[..]))
    }
    fn overlaps(&self, at: u64, len: u64) -> bool {
        ForkData::overlaps(self, at, len)
    }
    fn write_fork(&self, at: u64, out: &mut dyn Write) -> Result<u64> {
        ForkData::write_fork(self, at, out)
    }
}

impl<T: crate::apfs::ExternalForks> crate::apfs::ExternalForks for std::rc::Rc<T> {
    fn fork_at(&self, at: u64) -> Option<(u64, u64, &[(u64, u64)])> {
        (**self).fork_at(at)
    }
    fn overlaps(&self, at: u64, len: u64) -> bool {
        (**self).overlaps(at, len)
    }
    fn write_fork(&self, at: u64, out: &mut dyn Write) -> Result<u64> {
        (**self).write_fork(at, out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    const IMAGE: u64 = 0x40000;

    /// A pbzm container with stored chunks of at most `piece` bytes.
    fn pbzm(data: &[u8], piece: usize) -> Vec<u8> {
        let mut v = b"pbzm".to_vec();
        v.extend_from_slice(&(1u64 << 20).to_be_bytes());
        for c in data.chunks(piece) {
            v.extend_from_slice(&(c.len() as u64).to_be_bytes());
            v.extend_from_slice(&(c.len() as u64).to_be_bytes());
            v.extend_from_slice(c);
        }
        v
    }

    /// Small description of a patch to build; the defaults make a valid one.
    #[derive(Clone)]
    struct Spec {
        extents: Vec<(u64, u64)>,
        /// (size, csize, first extent, extent count, stored chunk lengths)
        forks: Vec<(u64, u64, u64, u64, Vec<u32>)>,
        counts_marker: u64,
        kind: u64,
        ty: u8,
        trailing: Vec<u8>,
        controls: Vec<(u64, u64)>,
        /// Literal override (default: built from the layout).
        literal: Option<Vec<u8>>,
        digest: [u8; 32],
    }

    fn fork_content(size: usize) -> Vec<u8> {
        // structured enough for the portable encoder to find something in
        (0..size).map(|i| ((i / 61) as u8) ^ ((i % 5) as u8)).collect()
    }

    fn gap_bytes(off: u64, len: u64) -> Vec<u8> {
        // runs of zero pages and non-zero pages, so both write paths run
        (off..off + len).map(|i| if (i / 4096) % 3 == 1 { 0 } else { (i % 251) as u8 + 1 }).collect()
    }

    impl Spec {
        /// One fork of 66536 bytes (two chunks) in an extent at 0x10000, `l0` and `l1` the stored
        /// chunk lengths recorded for it.
        fn new(l0: u32, l1: u32) -> Spec {
            let csize = 12 + l0 as u64 + l1 as u64;
            Spec {
                extents: vec![(0x10000, 0x20000)],
                forks: vec![(66536, csize, 0, 1, vec![l0, l1])],
                counts_marker: 24,
                kind: 1,
                ty: 14,
                trailing: vec![],
                controls: vec![],
                literal: None,
                digest: [0; 32],
            }
        }

        fn layout_gaps(&self) -> Vec<(u64, u64)> {
            let mut e = self.extents.clone();
            e.sort_unstable();
            let (mut gaps, mut cur) = (Vec::new(), 0u64);
            for (o, l) in e {
                if o > cur {
                    gaps.push((cur, o - cur));
                }
                cur = cur.max(o + l);
            }
            if cur < IMAGE {
                gaps.push((cur, IMAGE - cur));
            }
            gaps
        }

        fn literal_bytes(&self) -> Vec<u8> {
            if let Some(l) = &self.literal {
                return l.clone();
            }
            let mut v = Vec::new();
            for f in &self.forks {
                v.extend_from_slice(&fork_content(f.0 as usize));
            }
            for (o, l) in self.layout_gaps() {
                v.extend_from_slice(&gap_bytes(o, l));
            }
            v
        }

        fn metadata(&self) -> Vec<u8> {
            let mut m = self.digest.to_vec();
            for v in [IMAGE, self.counts_marker, self.extents.len() as u64, self.forks.len() as u64] {
                m.extend_from_slice(&v.to_le_bytes());
            }
            for &(o, l) in &self.extents {
                m.extend_from_slice(&o.to_le_bytes());
                m.extend_from_slice(&l.to_le_bytes());
            }
            for (size, csize, first, count, chunks) in &self.forks {
                for v in [*size, *csize, self.kind, *first, *count] {
                    m.extend_from_slice(&v.to_le_bytes());
                }
                m.push(self.ty);
                let mut off = 4 * (chunks.len() as u64 + 1);
                for &l in chunks {
                    m.extend_from_slice(&off.to_le_bytes());
                    m.extend_from_slice(&l.to_le_bytes());
                    off += l as u64;
                }
            }
            m.extend_from_slice(&self.trailing);
            m
        }

        fn build(&self) -> Vec<u8> {
            let lit = self.literal_bytes();
            let controls = if self.controls.is_empty() { vec![(0, lit.len() as u64)] } else { self.controls.clone() };
            let mut ctl = Vec::new();
            for (a, b) in controls {
                ctl.extend_from_slice(&a.to_le_bytes());
                ctl.extend_from_slice(&b.to_le_bytes());
            }
            // Small pieces so the literal stream has several chunks.
            assemble(&pbzm(&self.metadata(), 1 << 20), &pbzm(&ctl, 1 << 20), &pbzm(&lit, 40000))
        }
    }

    fn assemble(s0: &[u8], s1: &[u8], s2: &[u8]) -> Vec<u8> {
        let mut v = b"RIDIFF10".to_vec();
        v.extend_from_slice(&[1, 0, 1, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        let a = HEADER_LEN;
        let b = a + s0.len() as u64;
        let c = b + s1.len() as u64;
        let d = c + s2.len() as u64;
        for x in [a, b, c, d] {
            v.extend_from_slice(&x.to_le_bytes());
        }
        assert_eq!(v.len() as u64, HEADER_LEN);
        v.extend_from_slice(s0);
        v.extend_from_slice(s1);
        v.extend_from_slice(s2);
        v
    }

    fn temp_file() -> (File, std::path::PathBuf) {
        static N: AtomicU32 = AtomicU32::new(0);
        let p = std::env::temp_dir().join(format!("ridiff-test-{}-{}.img", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
        let f = std::fs::OpenOptions::new().read(true).write(true).create(true).truncate(true).open(&p).unwrap();
        (f, p)
    }

    fn run_patch(patch: &[u8], opts: &Options) -> (Result<Report>, Vec<u8>) {
        let (mut f, p) = temp_file();
        let src: Vec<u8> = patch.to_vec();
        let r = apply_with(&src, None, &mut f, &mut |_, _| {}, opts);
        drop(f);
        let out = std::fs::read(&p).unwrap_or_default();
        let _ = std::fs::remove_file(&p);
        (r, out)
    }

    fn portable() -> Options {
        Options { encoder: Encoder::Portable, verify_digest: false, threads: 3 }
    }

    fn err_of(patch: &[u8]) -> String {
        match run_patch(patch, &portable()).0 {
            Ok(_) => panic!("expected an error"),
            Err(e) => format!("{e:#}"),
        }
    }

    /// Decodes fork `idx` out of an output image with the crate's own decoders.
    fn decode_fork(img: &[u8], at: usize, size: usize) -> Vec<u8> {
        let n = size.div_ceil(BLOCK);
        let offs: Vec<usize> = (0..=n).map(|i| u32::from_le_bytes(img[at + 4 * i..at + 4 * i + 4].try_into().unwrap()) as usize).collect();
        let mut out = Vec::new();
        for i in 0..n {
            let want = (size - out.len()).min(BLOCK);
            out.extend(crate::codec::block(&img[at + offs[i]..at + offs[i + 1]], want).unwrap_or_else(|e| panic!("chunk {i}: {e:#}")));
        }
        out
    }

    fn check_image(img: &[u8], spec: &Spec) {
        assert_eq!(img.len() as u64, IMAGE);
        for (o, l) in spec.layout_gaps() {
            assert_eq!(&img[o as usize..(o + l) as usize], &gap_bytes(o, l)[..], "gap at {o:#x}");
        }
        assert_eq!(decode_fork(img, 0x10000, 66536), fork_content(66536));
        // after the fork stream the extent stays zero
        let csize = spec.forks[0].1 as usize;
        assert!(img[0x10000 + csize..0x30000].iter().all(|&b| b == 0));
    }

    #[test]
    fn portable_applies_a_patch_with_a_compressed_last_chunk() {
        // chunk 1 (1000 bytes) is recorded as compressed: slot 600
        let spec = Spec::new(40000, 600);
        let (r, img) = run_patch(&spec.build(), &portable());
        let rep = r.unwrap();
        check_image(&img, &spec);
        assert_eq!((rep.forks, rep.extents, rep.chunks, rep.encoder), (1, 1, 2, "portable"));
        assert_eq!(rep.literal_bytes, 66536 + 0x10000 + 0x10000);
        // The last offset is the fork's size, like Apple's.
        let n = u32::from_le_bytes(img[0x10008..0x1000c].try_into().unwrap()) as u64;
        assert_eq!(n, spec.forks[0].1);
        // zero pages of the plain regions are holes, not data
        assert!(rep.sparse_bytes > 0);
    }

    #[test]
    fn portable_applies_a_patch_with_a_stored_last_chunk() {
        // slot 1001 = 1000 + 1: the block is stored as 0xff + data
        let spec = Spec::new(40000, 1001);
        let (r, img) = run_patch(&spec.build(), &portable());
        r.unwrap();
        check_image(&img, &spec);
        let last = u32::from_le_bytes(img[0x10008..0x1000c].try_into().unwrap()) as usize;
        let prev = u32::from_le_bytes(img[0x10004..0x10008].try_into().unwrap()) as usize;
        assert_eq!(last - prev, 1001, "a stored chunk is not padded");
        assert_eq!(img[0x10000 + prev], 0xff);
    }

    #[test]
    fn portable_fails_cleanly_when_a_fork_does_not_fit() {
        // random data can only be stored (65537 bytes) but the patch leaves 2000
        let mut s = 1u64;
        let rnd: Vec<u8> = (0..66536)
            .map(|_| {
                s = s.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                (s >> 33) as u8
            })
            .collect();
        let mut spec = Spec::new(1000, 1000);
        let mut lit = rnd;
        for (o, l) in spec.layout_gaps() {
            lit.extend_from_slice(&gap_bytes(o, l));
        }
        spec.literal = Some(lit);
        let e = err_of(&spec.build());
        assert!(e.contains("portable encoder needs more"), "{e}");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn system_encoder_reproduces_the_recorded_layout_and_digest() {
        if !sys::available() {
            return;
        }
        let content = fork_content(66536);
        let mut scratch = sys::scratch();
        let e0 = sys::encode(&mut scratch, &content[..BLOCK]).unwrap();
        let e1 = sys::encode(&mut scratch, &content[BLOCK..]).unwrap();
        let (l0, l1) = (stored_len(e0.len()) as u32, stored_len(e1.len()) as u32);
        let mut spec = Spec::new(l0, l1);
        // what the image must be: gaps, then the fork stream with padded chunks
        let mut img = vec![0u8; IMAGE as usize];
        for (o, l) in spec.layout_gaps() {
            img[o as usize..(o + l) as usize].copy_from_slice(&gap_bytes(o, l));
        }
        let mut fork = Vec::new();
        let mut off = 12u32;
        fork.extend_from_slice(&off.to_le_bytes());
        for l in [l0, l1] {
            off += l;
            fork.extend_from_slice(&off.to_le_bytes());
        }
        for (e, l) in [(&e0, l0), (&e1, l1)] {
            fork.extend_from_slice(e);
            fork.resize(fork.len() + l as usize - e.len(), 0);
        }
        img[0x10000..0x10000 + fork.len()].copy_from_slice(&fork);
        spec.digest = Sha256::digest(&img).into();
        let (r, out) = run_patch(&spec.build(), &Options { encoder: Encoder::System, verify_digest: true, threads: 2 });
        let rep = r.unwrap();
        assert_eq!(rep.size_mismatches, 0);
        assert_eq!(rep.digest_ok, Some(true));
        assert_eq!(out, img);
        // a wrong digest is reported, not hidden
        spec.digest[0] ^= 1;
        let (r, _) = run_patch(&spec.build(), &Options { encoder: Encoder::System, verify_digest: true, threads: 2 });
        assert_eq!(r.unwrap().digest_ok, Some(false));
    }

    #[test]
    fn rejects_bad_headers() {
        let good = Spec::new(40000, 600).build();
        let mut v = good.clone();
        v[0] = b'X';
        assert!(err_of(&v).contains("not a RIDIFF10"));
        assert!(err_of(&good[..20]).contains("too short"));
        assert!(err_of(&good[..good.len() - 1]).contains("header says"));
        let mut v = good.clone();
        v.push(0);
        assert!(err_of(&v).contains("header says"));
        // stream starts out of order, inside the header, or past the end
        for (field, val) in [(0x1e, 10u64), (0x26, 1 << 40), (0x2e, 0x20), (0x26, 0x3e)] {
            let mut v = good.clone();
            v[field..field + 8].copy_from_slice(&val.to_le_bytes());
            let e = err_of(&v);
            assert!(e.contains("RIDIFF10") || e.contains("pbzm") || e.contains("stream"), "field {field:#x}: {e}");
        }
    }

    #[test]
    fn rejects_bad_metadata() {
        let cases: Vec<(&str, Box<dyn Fn(&mut Spec)>, &str)> = vec![
            ("marker", Box::new(|s| s.counts_marker = 25), "marker"),
            ("kind", Box::new(|s| s.kind = 2), "fork kind"),
            ("type", Box::new(|s| s.ty = 8), "decmpfs type"),
            ("trailing", Box::new(|s| s.trailing = vec![1, 2, 3]), "trailing"),
            ("extent past the image", Box::new(|s| s.extents = vec![(IMAGE - 0x1000, 0x20000)]), "past the end"),
            ("empty extent", Box::new(|s| s.extents = vec![(0x10000, 0)]), "empty extent"),
            ("extent overflow", Box::new(|s| { s.extents = vec![(u64::MAX - 5, 100)]; s.literal = Some(vec![0; 16]); }), "overflows"),
            ("extents too small", Box::new(|s| s.extents = vec![(0x10000, 100)]), "extents hold"),
            ("unowned extent", Box::new(|s| s.extents.push((0x30000, 0x1000))), "belongs to no fork"),
            ("two forks one extent", Box::new(|s| { let f = s.forks[0].clone(); s.forks.push(f); }), "owned twice"),
            ("first past the table", Box::new(|s| s.forks[0].2 = 5), "out of bounds"),
            ("no extents", Box::new(|s| s.forks[0].3 = 0), "out of bounds"),
            ("csize disagrees", Box::new(|s| s.forks[0].1 += 1), "compressed size says"),
            ("zero chunk length", Box::new(|s| { s.forks[0].4[0] = 0; s.forks[0].1 -= 40000; }), "stored length"),
            ("huge chunk length", Box::new(|s| { s.forks[0].4[0] = 70000; s.forks[0].1 += 30000; }), "stored length"),
            ("empty file", Box::new(|s| s.forks[0].0 = 0), "empty file"),
            ("size claims more chunks than the metadata holds", Box::new(|s| { s.forks[0].0 = 1 << 50; s.literal = Some(vec![0; 16]); }), "do not fit"),
        ];
        for (name, edit, want) in cases {
            let mut s = Spec::new(40000, 600);
            edit(&mut s);
            let e = err_of(&s.build());
            assert!(e.contains(want), "{name}: expected {want:?} in {e:?}");
        }
        // overlapping extents (a second fork over the first's range)
        let mut s = Spec::new(40000, 600);
        s.extents.push((0x18000, 0x20000));
        s.forks.push((66536, 12 + 40000 + 600, 1, 1, vec![40000, 600]));
        assert!(err_of(&s.build()).contains("overlap"));
        // absurd counts in the header of the metadata
        let mut m = Spec::new(40000, 600).metadata();
        m[48..56].copy_from_slice(&u64::MAX.to_le_bytes());
        let patch = assemble(&pbzm(&m, 1 << 20), &pbzm(&[0u8; 16], 16), &pbzm(&[0u8; 16], 16));
        assert!(err_of(&patch).contains("do not fit"));
    }

    #[test]
    fn rejects_bad_controls_and_literals() {
        // needs a baseline
        let mut s = Spec::new(40000, 600);
        let n = s.literal_bytes().len() as u64;
        s.controls = vec![(5, n)];
        let (r, _) = run_patch(&s.build(), &portable());
        assert!(format!("{:#}", r.unwrap_err()).contains("baseline"));
        // controls that disagree with the metadata
        let mut s = Spec::new(40000, 600);
        s.controls = vec![(0, n - 1)];
        assert!(err_of(&s.build()).contains("literal bytes"));
        // an empty controls stream
        let s = Spec::new(40000, 600);
        let patch = assemble(&pbzm(&s.metadata(), 1 << 20), &pbzm(&[], 16), &pbzm(&s.literal_bytes(), 40000));
        assert!(err_of(&patch).contains("controls"));
        // a literal stream that is too short, and one with extra bytes (controls updated to match)
        for delta in [-1i64, 1] {
            let mut s = Spec::new(40000, 600);
            let mut lit = s.literal_bytes();
            if delta < 0 {
                lit.pop();
            } else {
                lit.push(0);
            }
            let ctl: Vec<u8> = [0u64.to_le_bytes(), n.to_le_bytes()].concat();
            s.literal = Some(lit.clone());
            let patch = assemble(&pbzm(&s.metadata(), 1 << 20), &pbzm(&ctl, 16), &pbzm(&lit, 40000));
            let e = err_of(&patch);
            assert!(e.contains("early") || e.contains("left over"), "{e}");
        }
    }

    #[test]
    fn rejects_corrupt_pbzm_chunks() {
        let good = Spec::new(40000, 600).build();
        let hdr = parse_header(&good).unwrap();
        // corrupt the first chunk header of the literal stream: sizes, then payload kind
        let at = hdr.literal.start as usize + 12;
        let mut v = good.clone();
        v[at..at + 8].copy_from_slice(&(1u64 << 60).to_be_bytes());
        assert!(err_of(&v).contains("implausible"));
        let mut v = good.clone();
        v[at + 8..at + 16].copy_from_slice(&(1u64 << 24).to_be_bytes());
        assert!(err_of(&v).contains("runs past"));
        let mut v = good.clone();
        v[at + 8..at + 16].copy_from_slice(&1000u64.to_be_bytes());
        assert!(!err_of(&v).is_empty());
        // truncated chunk header at the end of the stream
        let mut v = good.clone();
        let l = v.len();
        v.extend_from_slice(&[0u8; 5]);
        v[0x36..0x3e].copy_from_slice(&((l + 5) as u64).to_le_bytes());
        assert!(err_of(&v).contains("truncated"));
        // a stream that is not a container at all
        let mut v = good.clone();
        let s = hdr.meta.start as usize;
        v[s..s + 4].copy_from_slice(b"nope");
        assert!(err_of(&v).contains("container"));
    }

    #[test]
    fn corrupt_input_never_panics() {
        let good = Spec::new(40000, 600).build();
        let opts = portable();
        // every truncation of the header region and a sweep over the rest
        for n in (0..0x80).chain((0x80..good.len()).step_by(997)) {
            let _ = run_patch(&good[..n], &opts).0.map(|_| ());
        }
        // single bit flips through the header, the metadata and the start of the literal stream
        let hdr = parse_header(&good).unwrap();
        let end = (hdr.literal.start + 80) as usize;
        for pos in 0..end {
            for bit in [0u8, 3, 7] {
                let mut v = good.clone();
                v[pos] ^= 1 << bit;
                let _ = run_patch(&v, &opts).0.map(|_| ());
            }
        }
        // the clean one still works
        assert!(run_patch(&good, &opts).0.is_ok());
    }

    #[test]
    fn corrupt_input_never_panics_without_the_forks() {
        let (good, _, _) = two_fork_patch(40000);
        let poke = |v: &[u8]| {
            let _ = skeleton_of(v).0.map(|_| ());
            if let Ok(fd) = ForkData::open(Box::new(v.to_vec()), 2) {
                for at in fd.forks().iter().map(|f| f.extents[0].0).collect::<Vec<_>>() {
                    let _ = fd.write_fork(at, &mut Vec::new());
                }
            }
        };
        for n in (0..0x80).chain((0x80..good.len()).step_by(997)) {
            poke(&good[..n]);
        }
        let hdr = parse_header(&good).unwrap();
        // the whole metadata and the literal stream's chunk headers (the forks are read from there)
        let ends: Vec<usize> = index_stream(&good, hdr.literal).unwrap().iter().flat_map(|c| (c.head as usize..c.head as usize + 20).collect::<Vec<_>>()).collect();
        for pos in (0..hdr.literal.start as usize + 12).chain(ends) {
            for bit in [0u8, 5] {
                let mut v = good.clone();
                v[pos] ^= 1 << bit;
                poke(&v);
            }
        }
        poke(&good);
    }

    #[test]
    fn missing_base_is_a_clear_error() {
        let mut s = Spec::new(40000, 600);
        let n = s.literal_bytes().len() as u64;
        s.controls = vec![(1, n)];
        let (mut f, p) = temp_file();
        let patch: Vec<u8> = s.build();
        let r = apply(&patch, None, &mut f, &mut |_, _| {});
        let _ = std::fs::remove_file(&p);
        let e = format!("{:#}", r.unwrap_err());
        assert!(e.contains("baseline") && e.contains("none was given"), "{e}");
    }

    /// Two forks in three extents (the second split over two), with contents that differ
    /// everywhere, built with literal chunks of `piece` bytes.
    fn two_fork_patch(piece: usize) -> (Vec<u8>, Spec, Vec<Vec<u8>>) {
        let mut s = Spec::new(40000, 600);
        // the chunk lengths only have to add up: nothing is encoded or decoded as LZBITMAP here
        s.extents = vec![(0x10000, 0x10000), (0x28000, 0x4000), (0x20000, 0x8000)];
        s.forks = vec![(66536, 12 + 40000 + 600, 0, 1, vec![40000, 600]), (200000, 20 + 4 * 4000, 1, 2, vec![4000; 4])];
        let contents: Vec<Vec<u8>> = [(66536usize, 7u64), (200000, 13)].iter().map(|&(n, k)| (0..n as u64).map(|i| ((i * k + i / 300) % 253) as u8).collect()).collect();
        let mut lit = contents.concat();
        for (o, l) in s.layout_gaps() {
            lit.extend_from_slice(&gap_bytes(o, l));
        }
        s.literal = Some(lit.clone());
        let ctl: Vec<u8> = [0u64.to_le_bytes(), (lit.len() as u64).to_le_bytes()].concat();
        let patch = assemble(&pbzm(&s.metadata(), 1 << 20), &pbzm(&ctl, 16), &pbzm(&lit, piece));
        (patch, s, contents)
    }

    fn skeleton_of(patch: &[u8]) -> (Result<Report>, Vec<u8>) {
        let (mut f, p) = temp_file();
        let src: Vec<u8> = patch.to_vec();
        let r = apply_skeleton(&src, &mut f, &mut |_, _| {}, 3);
        drop(f);
        let out = std::fs::read(&p).unwrap_or_default();
        let _ = std::fs::remove_file(&p);
        (r, out)
    }

    #[test]
    fn skeleton_writes_the_plain_bytes_and_leaves_the_forks_out() {
        // piece sizes that put the fork/plain boundary inside a chunk, on one, and one big chunk
        for piece in [40000, 1000, 266536 / 8, 1 << 20] {
            let (patch, spec, _) = two_fork_patch(piece);
            let (r, img) = skeleton_of(&patch);
            let rep = r.unwrap_or_else(|e| panic!("piece {piece}: {e:#}"));
            assert_eq!((rep.encoder, rep.chunks, rep.fork_bytes, rep.forks), ("none", 0, 0, 2));
            assert_eq!(img.len() as u64, IMAGE);
            for (o, l) in spec.layout_gaps() {
                assert_eq!(&img[o as usize..(o + l) as usize], &gap_bytes(o, l)[..], "piece {piece}: gap at {o:#x}");
            }
            for &(o, l) in &spec.extents {
                assert!(img[o as usize..(o + l) as usize].iter().all(|&b| b == 0), "piece {piece}: extent at {o:#x} is not empty");
            }
        }
        // the same image as the full apply, outside the extents
        let spec = Spec::new(40000, 600);
        let (full, mut masked) = run_patch(&spec.build(), &portable());
        full.unwrap();
        masked[0x10000..0x30000].fill(0);
        let (r, skel) = skeleton_of(&spec.build());
        r.unwrap();
        assert_eq!(skel, masked);
    }

    #[test]
    fn skeleton_checks_the_patch_like_apply() {
        let mut s = Spec::new(40000, 600);
        let n = s.literal_bytes().len() as u64;
        s.controls = vec![(0, n - 1)];
        let e = format!("{:#}", skeleton_of(&s.build()).0.unwrap_err());
        assert!(e.contains("literal bytes"), "{e}");
        let mut s = Spec::new(40000, 600);
        s.controls = vec![(3, n)];
        assert!(format!("{:#}", skeleton_of(&s.build()).0.unwrap_err()).contains("baseline"));
        // a literal stream one byte short of what the metadata needs
        let s = Spec::new(40000, 600);
        let mut lit = s.literal_bytes();
        lit.pop();
        let ctl: Vec<u8> = [0u64.to_le_bytes(), n.to_le_bytes()].concat();
        let patch = assemble(&pbzm(&s.metadata(), 1 << 20), &pbzm(&ctl, 16), &pbzm(&lit, 40000));
        assert!(format!("{:#}", skeleton_of(&patch).0.unwrap_err()).contains("literal stream holds"));
        assert!(ForkData::open(Box::new(patch), 2).is_err());
    }

    #[test]
    fn fork_data_serves_every_fork_from_the_literal_stream() {
        for piece in [40000, 1000, 266536 / 8, 1 << 20, 65536] {
            let (patch, _, contents) = two_fork_patch(piece);
            for threads in [1, 4] {
                let fd = ForkData::open(Box::new(patch.clone()), threads).unwrap();
                assert_eq!(fd.forks().len(), 2);
                assert_eq!((fd.forks()[0].literal, fd.forks()[1].literal), (0, 66536));
                assert_eq!(fd.forks()[1].extents, vec![(0x28000, 0x4000), (0x20000, 0x8000)]);
                // twice in a row and in reverse order: the recent-chunk cache must not change bytes
                for at in [0x28000u64, 0x10000, 0x28000, 0x10000] {
                    let want = if at == 0x10000 { &contents[0] } else { &contents[1] };
                    let mut got = Vec::new();
                    assert_eq!(fd.write_fork(at, &mut got).unwrap(), want.len() as u64);
                    assert!(got == *want, "piece {piece} threads {threads}: fork at {at:#x} differs");
                }
                assert_eq!(fd.served_bytes.get(), 2 * (66536 + 200000));
                // only the starts of forks are forks; the second extent of fork 1 is not one
                assert!(fd.fork_at(0x20000).is_none());
                assert!(fd.write_fork(0x20000, &mut Vec::new()).is_err());
                let (size, csize, ex) = crate::apfs::ExternalForks::fork_at(&fd, 0x10000).unwrap();
                assert_eq!((size, csize, ex), (66536, 12 + 40600, &[(0x10000u64, 0x10000u64)][..]));
            }
        }
    }

    #[test]
    fn read_ahead_serves_any_order() {
        // ~270 chunks of 1000 bytes, read in ranges that go forward, jump ahead and go back
        let (patch, spec, _) = two_fork_patch(1000);
        let lit = spec.literal.clone().unwrap();
        let fd = ForkData::open(Box::new(patch), 3).unwrap();
        let mut x = 7u64;
        let mut ranges: Vec<(u64, u64)> = (0..400u64).map(|k| (k * 600, 1500)).collect();
        for _ in 0..300 {
            x = x.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            let off = (x >> 33) % lit.len() as u64;
            ranges.push((off, ((x >> 13) % 9000).min(lit.len() as u64 - off)));
        }
        ranges.retain(|&(o, l)| o + l <= lit.len() as u64);
        for (o, l) in ranges {
            let mut got = Vec::new();
            fd.write_literal(o, l, &mut got).unwrap();
            assert!(got == lit[o as usize..(o + l) as usize], "{o}+{l}");
        }
        assert!(fd.write_literal(lit.len() as u64 - 1, 2, &mut Vec::new()).is_err());
    }

    /// A patch of which some parts are not there: the copy on the installer's USB drive without a network.
    struct Holes(Vec<u8>, Vec<(u64, u64)>, std::sync::Arc<AtomicU32>);

    impl ReadAt for Holes {
        fn read_at(&self, off: u64, buf: &mut [u8]) -> std::io::Result<usize> {
            if self.1.iter().any(|&(a, b)| off < b && a < off + buf.len() as u64) {
                self.2.fetch_add(1, Ordering::SeqCst);
                return Err(std::io::Error::other("not on this drive"));
            }
            self.0.read_at(off, buf)
        }
        fn len(&self) -> u64 {
            self.0.len() as u64
        }
    }

    #[test]
    fn read_ahead_does_not_need_the_chunks_nobody_needs() {
        let (patch, spec, _) = two_fork_patch(1000);
        let lit = spec.literal.clone().unwrap();
        let mut known = walk_chunks(&patch).unwrap();
        // chunks 20 to 119 are neither needed nor there; 200 is needed, and missing all the same
        known[20..120].iter_mut().for_each(|c| c.need = false);
        let hole = |c: &KnownChunk| (c.head, c.head + 16 + c.stored);
        let holes: Vec<(u64, u64)> = known[20..120].iter().chain([&known[200]]).map(hole).collect();
        for threads in [1, 2, 16] {
            let asked = std::sync::Arc::new(AtomicU32::new(0));
            let fd = ForkData::open_with(Box::new(Holes(patch.clone(), holes.clone(), asked.clone())), Some(&known), threads).unwrap();
            let read = |i: usize| {
                let mut got = Vec::new();
                fd.write_literal(i as u64 * 1000, 1000, &mut got).map(|()| assert!(got == lit[i * 1000..(i + 1) * 1000], "chunk {i}"))
            };
            (0..20).chain(120..150).for_each(|i| read(i).unwrap());
            assert_eq!(asked.load(Ordering::SeqCst), 0, "{threads} threads: a chunk nobody needs was asked for");
            // (16 threads look 48 chunks ahead.) The guess at 200 fails on the way there, which is nobody's business until 200 itself is asked for
            (150..200).for_each(|i| read(i).unwrap());
            assert!(format!("{:#}", read(200).unwrap_err()).contains("not on this drive"));
            (201..220).for_each(|i| read(i).unwrap());
            // and one marked as not needed is still an error, not wrong bytes, when it is asked for
            assert!(read(50).is_err());
            read(10).unwrap();
        }
    }

    #[test]
    fn fork_data_knows_which_bytes_the_skeleton_lacks() {
        let (patch, _, _) = two_fork_patch(40000);
        let fd = ForkData::open(Box::new(patch), 2).unwrap();
        // extents: 0x10000..0x20000, 0x20000..0x28000, 0x28000..0x2c000
        for (at, len, want) in [
            (0u64, 0x10000u64, false),
            (0, 0x10001, true),
            (0x1ffff, 1, true),
            (0x20000, 0x1000, true),
            (0x2bfff, 1, true),
            (0x2c000, 0x1000, false),
            (0x2c000, u64::MAX, false),
            (0x40000, 0, false),
            (0, u64::MAX, true),
        ] {
            assert_eq!(fd.overlaps(at, len), want, "{at:#x}+{len:#x}");
        }
    }

    #[test]
    fn metadata_layout_numbers() {
        let spec = Spec::new(40000, 600);
        let l = parse_metadata(&spec.metadata()).unwrap();
        assert_eq!((l.image_size, l.extents.len(), l.forks.len()), (IMAGE, 1, 1));
        assert_eq!(l.gaps, vec![(0, 0x10000), (0x30000, IMAGE - 0x30000)]);
        assert_eq!(l.fork_bytes(), 66536);
        assert_eq!(l.gap_bytes(), 0x10000 + IMAGE - 0x30000);
        assert_eq!(l.forks[0].chunks, vec![40000, 600]);
        assert_eq!(stored_len(1000), 1000 + 15 + 32);
    }
}
