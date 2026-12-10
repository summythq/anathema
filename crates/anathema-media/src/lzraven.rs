//! LZRAVEN decompressor (Apple COMPRESSION_LZRAVEN, 0xD05), pure safe Rust.
//!
//! This is a port of the decode path of liblzraven, a clean-room C11 implementation
//! (0BSD licensed, by anat0m1a, commit 700b88c4b2e1b1d96e499d172dfa0b8e5d9134ab), scalar
//! kernel only. The stream format is an 8-byte header (`2B 00 CA EC`, params), a chain of
//! blocks (u32: payload size in bits 31..12, flags in 11..0) ended by an all-zero word. Each
//! block is an 8-way interleaved adaptive rANS stream driving an LZMA-style grammar, and
//! decodes to 512 KiB except the last. Afterwards the ARM64 / x86 branch prefilters flagged
//! per block are undone.
//!
//! Every cursor is `usize`, all arithmetic that the C does modulo 2^32 / 2^64 is explicit
//! `wrapping_*`, and every output access is bounds checked, so malformed input returns `Err`
//! and never panics. The output buffer is exactly `expected_len` bytes.

use anyhow::{anyhow, bail, Result};

const MAGIC: [u8; 4] = [0x2B, 0x00, 0xCA, 0xEC];
const BLOCK_SIZE: usize = 0x80000;
const MAX_BLOCKS: usize = 8192;
const TAIL: usize = 32;
const LADDER_MAX: u32 = 330;
const M: u32 = 16384;

type St<T> = std::result::Result<T, &'static str>;

// ---------------------------------------------------------------------------------------
// Grammar tables (grammar.h)
// ---------------------------------------------------------------------------------------

/// Literals since the last match, saturating at 4. Values 0..=2 select the matched-literal path.
const LIT_LAM_CTX: [u8; 14] = [4, 3, 3, 2, 1, 2, 1, 2, 1, 0, 0, 0, 0, 0];
/// State transition row for a literal.
const LIT_ROW: [u8; 14] = [0, 0, 0, 2, 3, 1, 5, 1, 7, 4, 6, 8, 6, 8];

/// `cmd` is 0..=15 for a command and 16 for a literal.
fn next_state(cmd: u32, state: u8) -> u8 {
    if cmd == 16 {
        return LIT_ROW[(state as usize) % 14];
    }
    let lit = state <= 8;
    if cmd <= 6 {
        if lit { 11 } else { 13 }
    } else if cmd == 7 {
        if lit { 9 } else { 12 }
    } else if lit {
        10
    } else {
        12
    }
}

// ---------------------------------------------------------------------------------------
// Adaptation targets (rans.h)
// ---------------------------------------------------------------------------------------

const LO_TARGET: [u16; 16] = [32, 64, 96, 128, 160, 192, 224, 256, 288, 320, 352, 384, 416, 448, 480, 512];
const HI_TARGET: [[u16; 16]; 2] = [
    [15967, 15999, 16031, 16063, 16095, 16127, 16159, 16191, 16223, 16255, 16287, 16319, 16351, 16383, 16415, 16447],
    [16031, 16063, 16095, 16127, 16159, 16191, 16223, 16255, 16287, 16319, 16351, 16383, 16415, 16447, 16479, 16511],
];

// ---------------------------------------------------------------------------------------
// Persistent probability model (model.h / model.c)
// ---------------------------------------------------------------------------------------

type Cdf = [u16; 16];

struct Model {
    is_match: [[u16; 4]; 14],
    cmd: [Cdf; 14],
    lam_hi: [[[Cdf; 16]; 4]; 3],
    lam_lo: [[Cdf; 16]; 3],
    lit_hi: [[Cdf; 4]; 4],
    lit_lo: [[[Cdf; 16]; 4]; 4],
    rep_short_len: [Cdf; 4],
    rep_len1: [Cdf; 4],
    rep_len2: [Cdf; 4],
    rep_len_esc10: Cdf,
    rep_len_esc14: Cdf,
    mat_len1: [[Cdf; 4]; 7],
    mat_len2: [Cdf; 4],
    mat_len_esc10: Cdf,
    mat_len_esc14: Cdf,
    dist: [[Cdf; 2]; 7],
    reps: [u32; 4],
    prev_len: u32,
    state: u8,
}

const fn uniform() -> Cdf {
    let mut c = [0u16; 16];
    let mut k = 0;
    while k < 16 {
        c[k] = (1024 * (k + 1)) as u16;
        k += 1;
    }
    c
}

/// Inclusive prefix sums of a count table scaled by 256 (they end at exactly 16384).
const fn counts(t: &[u8; 16]) -> Cdf {
    let mut c = [0u16; 16];
    let mut acc = 0u32;
    let mut k = 0;
    while k < 16 {
        acc += t[k] as u32;
        c[k] = (acc * 256) as u16;
        k += 1;
    }
    c
}

const LIT_STATE_COUNT: [u8; 16] = [17, 1, 1, 1, 1, 1, 1, 17, 17, 1, 1, 1, 1, 1, 1, 1];
const MAT_STATE_COUNT: [u8; 16] = [17, 17, 17, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1];

impl Model {
    fn new() -> Box<Model> {
        let u = uniform();
        let mut cmd = [uniform(); 14];
        for (s, c) in cmd.iter_mut().enumerate() {
            *c = counts(if s <= 8 { &LIT_STATE_COUNT } else { &MAT_STATE_COUNT });
        }
        Box::new(Model {
            is_match: [[8192; 4]; 14],
            cmd,
            lam_hi: [[[u; 16]; 4]; 3],
            lam_lo: [[u; 16]; 3],
            lit_hi: [[u; 4]; 4],
            lit_lo: [[[u; 16]; 4]; 4],
            rep_short_len: [u; 4],
            rep_len1: [u; 4],
            rep_len2: [u; 4],
            rep_len_esc10: u,
            rep_len_esc14: u,
            mat_len1: [[u; 4]; 7],
            mat_len2: [u; 4],
            mat_len_esc10: u,
            mat_len_esc14: u,
            dist: [[u; 2]; 7],
            reps: [1; 4],
            prev_len: 0,
            state: 0,
        })
    }
}

// ---------------------------------------------------------------------------------------
// 8-way interleaved rANS (rans.h)
// ---------------------------------------------------------------------------------------

struct Rans<'a> {
    st: [u64; 8],
    w: &'a [u8],
    wpos: usize,
    wcount: usize,
    next: u32,
    err: bool,
}

#[inline(always)]
fn rd32(p: &[u8], at: usize) -> u32 {
    match p.get(at..at.wrapping_add(4)) {
        Some(b) => u32::from_le_bytes([b[0], b[1], b[2], b[3]]),
        None => 0,
    }
}

impl<'a> Rans<'a> {
    /// Seeds the eight states from the head of a block payload; `None` if it is too short.
    fn init(payload: &'a [u8]) -> Option<Rans<'a>> {
        let wcount = payload.len() / 4;
        if wcount < 2 {
            return None;
        }
        let mut r = Rans { st: [0; 8], w: payload, wpos: 2, wcount, next: 0, err: false };
        r.st[0] = ((rd32(payload, 0) as u64) << 32) | rd32(payload, 4) as u64;
        for i in 1..8 {
            let lo = r.bypass_at(0, 32);
            let k = r.bypass_at(0, 5) as u32;
            let hi = (1u64 << k).wrapping_add(if k != 0 { r.bypass_at(0, k) } else { 0 });
            r.st[i] = lo | (hi << 32);
        }
        if r.err {
            None
        } else {
            Some(r)
        }
    }

    #[inline(always)]
    fn renorm(&mut self, i: usize) {
        if (self.st[i] >> 32) == 0 {
            if self.wpos >= self.wcount {
                self.err = true;
                return;
            }
            self.st[i] = (self.st[i] << 32) | rd32(self.w, 4 * self.wpos) as u64;
            self.wpos += 1;
        }
    }

    #[inline(always)]
    fn bypass_at(&mut self, i: usize, n: u32) -> u64 {
        self.renorm(i);
        let v = self.st[i] & ((1u64 << n) - 1); // n <= 32
        self.st[i] >>= n;
        v
    }

    #[inline(always)]
    fn bypass(&mut self, n: u32) -> u32 {
        let i = (self.next & 7) as usize;
        self.next = self.next.wrapping_add(1);
        self.bypass_at(i, n) as u32
    }

    /// One adaptive binary symbol.
    #[inline(always)]
    fn bit(&mut self, probs: &mut [u16; 4], k: usize) -> bool {
        let i = (self.next & 7) as usize;
        self.next = self.next.wrapping_add(1);
        self.renorm(i);
        let st = self.st[i];
        let x = (st & 0x3FFF) as u32;
        let p = probs[k] as u32;
        let (b, cum, f);
        if x < p {
            b = false;
            cum = 0;
            f = p;
            probs[k] = (p + ((M - p) >> 5)) as u16;
        } else {
            b = true;
            cum = p;
            f = M - p;
            probs[k] = (p - (p >> 5)) as u16;
        }
        self.st[i] = (f as u64).wrapping_mul(st >> 14).wrapping_add(x as u64).wrapping_sub(cum as u64);
        b
    }

    /// One adaptive 16-ary symbol; `RATE` is 6 or 7.
    #[inline(always)]
    fn sym<const RATE: u32>(&mut self, cdf: &mut Cdf) -> usize {
        let i = (self.next & 7) as usize;
        self.next = self.next.wrapping_add(1);
        self.renorm(i);
        let st = self.st[i];
        let x = (st & 0x3FFF) as u32;

        let mut gt = 0usize;
        for &c in cdf.iter() {
            gt += (c as u32 > x) as usize;
        }
        // cdf[15] == 16384 is a fixed point, so gt >= 1; min() just keeps the index total.
        let s = (16 - gt).min(15);
        let lo = (cdf[(s + 15) & 15] & 0x3FFF) as u32;
        let f = cdf[s].wrapping_sub(lo as u16) as u32;

        let hi_t = &HI_TARGET[(RATE - 6) as usize];
        for j in 0..16 {
            let c = cdf[j] as i32;
            let t = if (c as u32) > x { hi_t[j] as i32 } else { LO_TARGET[j] as i32 };
            cdf[j] = (c + ((t - c) >> RATE)) as u16;
        }

        self.st[i] = (f as u64).wrapping_mul(st >> 14).wrapping_add(x as u64).wrapping_sub(lo as u64);
        s
    }
}

/// The shared length ladder; returns 0..=330, the caller adds the base.
fn ladder(r: &mut Rans, rung1: &mut Cdf, esc10: &mut Cdf, esc14: &mut Cdf, rung2: &mut Cdf) -> u32 {
    let s1 = r.sym::<6>(rung1) as u32;
    if s1 <= 9 {
        return s1;
    }
    if s1 == 15 {
        return LADDER_MAX;
    }
    let (hi, s2);
    if s1 == 10 {
        hi = 10;
        s2 = r.sym::<6>(esc10) as u32;
    } else if s1 == 14 {
        hi = r.sym::<6>(esc14) as u32 + 14;
        s2 = r.sym::<6>(rung2) as u32;
    } else {
        hi = s1;
        s2 = r.sym::<6>(rung2) as u32;
    }
    (16 * hi + s2).saturating_sub(150)
}

// ---------------------------------------------------------------------------------------
// Block decoder (block.c / block_body.h)
// ---------------------------------------------------------------------------------------

/// Decodes one entropy-coded block into `dst[dst_pos..]`; returns its length.
fn decode_block(m: &mut Model, payload: &[u8], dst: &mut [u8], dst_pos: usize) -> St<usize> {
    let mut r = Rans::init(payload).ok_or("corrupt entropy-coded block")?;

    // Block size: 5-bit exponent from state 0, mantissa from state 1, zig-zag delta against
    // the previous block's size.
    let k = r.bypass_at(0, 5) as u32;
    let value: u32;
    if k != 0 {
        value = r.bypass_at(1, k).wrapping_add((1u64 << k) - 1) as u32;
        r.next = 2;
    } else {
        value = 0;
        r.next = 1;
    }
    if r.err {
        return Err("corrupt entropy-coded block");
    }
    let mask = 0u32.wrapping_sub(value & 1);
    let delta = (value >> 1) ^ mask;
    let size32 = m.prev_len.wrapping_add(delta);
    m.prev_len = size32;
    let size = size32 as usize;

    if size < 2 * TAIL || size > BLOCK_SIZE {
        return Err("bad block framing");
    }
    if size > dst.len().saturating_sub(dst_pos) {
        return Err("output buffer too small");
    }

    let coded_end = dst_pos + size - TAIL;
    let mut pos = dst_pos;

    if pos == 0 {
        dst[0] = r.bypass(8) as u8;
        pos = 1;
    }

    while pos < coded_end {
        let ps = pos & 3;
        let state = m.state;
        if r.err {
            return Err("corrupt entropy-coded block");
        }

        if r.bit(&mut m.is_match[state as usize % 14], ps) {
            // literal
            let prev = dst[pos - 1] as usize;
            let t2 = prev >> 6;
            let lam = LIT_LAM_CTX[state as usize % 14] as usize;
            let (hi, lo);
            if lam <= 2 {
                let rep0 = m.reps[0] as usize;
                if rep0 == 0 || rep0 > pos {
                    return Err("match distance out of range");
                }
                let mb = dst[pos - rep0] as usize;
                hi = r.sym::<6>(&mut m.lam_hi[lam][t2][mb >> 4]);
                if hi == (mb >> 4) {
                    lo = r.sym::<6>(&mut m.lam_lo[lam][mb & 15]);
                } else {
                    lo = r.sym::<7>(&mut m.lit_lo[ps][t2][hi]);
                }
            } else {
                hi = r.sym::<7>(&mut m.lit_hi[ps][t2]);
                lo = r.sym::<7>(&mut m.lit_lo[ps][t2][hi]);
            }
            dst[pos] = ((hi << 4) | lo) as u8;
            m.state = next_state(16, state);
            pos += 1;
            continue;
        }

        // command
        let cmd = r.sym::<6>(&mut m.cmd[state as usize % 14]) as u32;
        let length: usize;
        let dist: u64;
        if cmd <= 6 {
            let c = cmd as usize;
            length = 2 + ladder(&mut r, &mut m.mat_len1[c][ps], &mut m.mat_len_esc10, &mut m.mat_len_esc14, &mut m.mat_len2[ps]) as usize;
            let d1 = r.sym::<7>(&mut m.dist[c][0]) as u32;
            let d2 = r.sym::<7>(&mut m.dist[c][1]) as u64;
            if cmd == 0 {
                dist = ((d1 as u64) << 4) + d2 + 1;
            } else {
                let kk = (d1 >> 2) + 4 * cmd; // 4..=27
                let extra = r.bypass(kk - 2) as u64;
                dist = ((4 | (d1 & 3)) as u64) * (1u64 << (kk + 2)) + (extra << 4) + d2 + 1;
            }
            if dist == 0 || dist > pos as u64 {
                return Err("match distance out of range");
            }
            m.reps[3] = m.reps[2];
            m.reps[2] = m.reps[1];
            m.reps[1] = m.reps[0];
            m.reps[0] = u32::try_from(dist).map_err(|_| "match distance out of range")?;
        } else if cmd == 7 {
            length = 1;
            dist = m.reps[0] as u64;
            if dist == 0 || dist > pos as u64 {
                return Err("match distance out of range");
            }
        } else {
            let slot = if cmd <= 11 { cmd - 8 } else { cmd - 12 } as usize;
            dist = m.reps[slot] as u64;
            if cmd <= 11 {
                length = 2 + r.sym::<6>(&mut m.rep_short_len[ps]);
            } else {
                length = 18 + ladder(&mut r, &mut m.rep_len1[ps], &mut m.rep_len_esc10, &mut m.rep_len_esc14, &mut m.rep_len2[ps]) as usize;
            }
            if dist == 0 || dist > pos as u64 {
                return Err("match distance out of range");
            }
            if slot != 0 {
                for j in (1..=slot).rev() {
                    m.reps[j] = m.reps[j - 1];
                }
                m.reps[0] = dist as u32;
            }
        }

        // The 32-byte tail is not entropy coded: a match may not run past `coded_end`.
        if length > coded_end - pos {
            return Err("corrupt entropy-coded block");
        }
        copy_match(dst, pos, dist as usize, length);
        pos += length;
        m.state = next_state(cmd, state);
    }

    // Uncoded 32-byte tail: the eight states, each with a high half of exactly 1.
    if r.err {
        return Err("corrupt entropy-coded block");
    }
    if r.st.iter().any(|s| (s >> 32) != 1) {
        return Err("corrupt entropy-coded block");
    }
    // The payload must be consumed exactly.
    if r.wpos != r.wcount {
        return Err("corrupt entropy-coded block");
    }
    for (i, s) in r.st.iter().enumerate() {
        let at = coded_end + 4 * i;
        dst[at..at + 4].copy_from_slice(&(*s as u32).to_le_bytes());
    }
    Ok(size)
}

/// `dst[pos + i] = dst[pos - dist + i]` for `i < len`, forward, so overlap repeats the pattern.
/// The caller guarantees `1 <= dist <= pos` and `pos + len <= dst.len()`.
#[inline(always)]
fn copy_match(dst: &mut [u8], pos: usize, dist: usize, len: usize) {
    let src = pos - dist;
    if dist >= len {
        dst.copy_within(src..src + len, pos);
    } else if dist == 1 {
        let b = dst[src];
        dst[pos..pos + len].fill(b);
    } else if len < 16 {
        for n in 0..len {
            dst[pos + n] = dst[src + n];
        }
    } else {
        // Copy the period, then keep doubling: after `c` bytes (a multiple of `dist`) the
        // region [src, pos + c) is periodic, so up to `c + dist` bytes can be copied disjointly.
        let mut c = 0;
        while c < len {
            let n = (c + dist).min(len - c);
            dst.copy_within(src..src + n, pos + c);
            c += n;
        }
    }
}

// ---------------------------------------------------------------------------------------
// BCJ prefilters (bcj.c), decode direction
// ---------------------------------------------------------------------------------------

fn bcj_arm64_decode(buf: &mut [u8], phase: usize, base: u64) {
    let len = buf.len();
    if len < 64 {
        return;
    }
    let last = len - 4;
    let mut off = phase & 3;
    while off <= last {
        let w = rd32(buf, off);
        let pos = base.wrapping_add(off as u64);
        if (w & 0xFC00_0000) == 0x9400_0000 {
            if (w.wrapping_add(0x0080_0000) & 0x0300_0000) == 0 {
                let delta = (pos >> 2) as u32;
                let t = w.wrapping_sub(delta) & 0x00FF_FFFF;
                let s = (t >> 23) & 1;
                buf[off..off + 4].copy_from_slice(&(0x9400_0000 | (s << 25) | (s << 24) | t).to_le_bytes());
            }
        } else if (w & 0x9F00_0000) == 0x9000_0000 && (w.wrapping_add(0x0040_0000) & 0x0080_0000) == 0 {
            let immlo = (w >> 29) & 3;
            let immhi = (w >> 5) & 0x7FFFF;
            let delta = (pos >> 12) as u32;
            let u = (immlo << 18) | (immhi & 0x3FFFF);
            let v = u.wrapping_sub(delta) & 0x000F_FFFF;
            let nlo = v & 3;
            let nhi = ((v >> 2) & 0x3FFFF) | (((v >> 19) & 1) << 18);
            buf[off..off + 4].copy_from_slice(&((w & 0x9000_001F) | (nlo << 29) | (nhi << 5)).to_le_bytes());
        }
        off += 4;
    }
}

fn bcj_x86_decode(buf: &mut [u8], base: u64) {
    let len = buf.len();
    if len < 64 {
        return;
    }
    let last = len - 5;
    let mut p = 0usize;
    while p <= last {
        if (buf[p] & 0xFE) != 0xE8 {
            p += 1;
            continue;
        }
        let q = p + 1;
        if buf[q + 3] != 0x00 && buf[q + 3] != 0xFF {
            p += 4;
            continue;
        }
        let pos = base.wrapping_add(q as u64) as u32;
        let mut a = ((buf[q] as u32) << 16) | ((buf[q + 1] as u32) << 8) | buf[q + 2] as u32;
        a |= ((buf[q + 3] & 1) as u32) << 24;
        let mut r = a.wrapping_sub(pos) & 0x01FF_FFFF;
        if (r & 0x0100_0000) != 0 {
            r |= 0xFE00_0000;
        }
        buf[q..q + 4].copy_from_slice(&r.to_le_bytes());
        p += 5;
    }
}

/// Undoes the per-block prefilters in 512 KiB chunks (x86 first, then ARM64).
fn apply_filters(dst: &mut [u8], flags: &[u16]) {
    let total = dst.len();
    for (k, &fl) in flags.iter().enumerate() {
        let fl = fl as u32;
        if fl & 6 == 0 {
            continue;
        }
        let base = k * BLOCK_SIZE;
        if base > total || total - base < 64 {
            continue;
        }
        let end = if total - base < BLOCK_SIZE { total } else { base + BLOCK_SIZE };
        let chunk = &mut dst[base..end];
        if fl & 4 != 0 {
            bcj_x86_decode(chunk, base as u64);
        }
        if fl & 2 != 0 {
            bcj_arm64_decode(chunk, ((fl >> 10) & 3) as usize, base as u64);
        }
    }
}

// ---------------------------------------------------------------------------------------
// Stream driver (stream.c)
// ---------------------------------------------------------------------------------------

fn decode_stream(src: &[u8], dst: &mut [u8]) -> St<usize> {
    if src.len() < 12 {
        return Err("truncated stream");
    }
    if src[..4] != MAGIC {
        return Err("bad stream magic");
    }
    if rd32(src, 4) & 0x03FF_FFFF != 0 {
        return Err("reserved params bits set");
    }

    let mut model = Model::new();
    let mut block_flags = [0u16; MAX_BLOCKS];
    let mut out = 0usize;
    let mut hdr = 8usize;
    let mut nblocks = 0usize;

    loop {
        let h = rd32(src, hdr);
        if h < 0x1000 {
            break; // terminator
        }
        let csize = (h >> 12) as usize;
        let flags = (h & 0xFFF) as u16;
        let pay = hdr + 4;

        if out >= dst.len() {
            return Err("output buffer too small");
        }
        if out % BLOCK_SIZE != 0 {
            return Err("bad block framing");
        }
        if csize > src.len() - pay {
            return Err("truncated stream");
        }
        if nblocks >= MAX_BLOCKS {
            return Err("stream exceeds the block limit");
        }
        block_flags[nblocks] = flags;
        nblocks += 1;

        let body = &src[pay..pay + csize];
        let n = if flags & 1 != 0 {
            if csize > dst.len() - out {
                return Err("output buffer too small");
            }
            dst[out..out + csize].copy_from_slice(body);
            csize
        } else {
            decode_block(&mut model, body, dst, out)?
        };

        out += n;
        hdr = pay + csize;
        if hdr > src.len() || src.len() - hdr < 4 {
            return Err("truncated stream");
        }
    }

    if out != 0 {
        apply_filters(&mut dst[..out], &block_flags[..nblocks]);
    }
    Ok(out)
}

/// Decodes one LZRAVEN stream (starting with `2B 00 CA EC`) that must produce exactly
/// `expected_len` bytes.
pub fn decode(src: &[u8], expected_len: usize) -> Result<Vec<u8>> {
    let mut dst = vec![0u8; expected_len];
    let n = decode_stream(src, &mut dst).map_err(|e| anyhow!("lzraven: {e}"))?;
    if n != expected_len {
        bail!("lzraven: decoded {n} bytes, expected {expected_len}");
    }
    Ok(dst)
}
