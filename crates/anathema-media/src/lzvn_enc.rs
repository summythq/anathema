//! LZVN encoder: a Rust port of lzvn_encode_base.c from Apple's lzfse reference library, the encoder Apple's own
//! decmpfs type 8 (LZVN chunks in the resource fork) files are made with. Same match finder, hash table and
//! instruction choice, so streams decode with the kernel's LZVN decoder (and codec::lzvn_raw).
//!
//! Copyright (c) 2015-2016, Apple Inc. All rights reserved.
//!
//! Redistribution and use in source and binary forms, with or without modification, are permitted provided that the
//! following conditions are met:
//!
//! 1.  Redistributions of source code must retain the above copyright notice, this list of conditions and the
//!     following disclaimer.
//! 2.  Redistributions in binary form must reproduce the above copyright notice, this list of conditions and the
//!     following disclaimer in the documentation and/or other materials provided with the distribution.
//! 3.  Neither the name of the copyright holder(s) nor the names of any contributors may be used to endorse or promote
//!     products derived from this software without specific prior written permission.
//!
//! THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS "AS IS" AND ANY EXPRESS OR IMPLIED WARRANTIES,
//! INCLUDING, BUT NOT LIMITED TO, THE IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR A PARTICULAR PURPOSE ARE
//! DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT HOLDER OR CONTRIBUTORS BE LIABLE FOR ANY DIRECT, INDIRECT, INCIDENTAL,
//! SPECIAL, EXEMPLARY, OR CONSEQUENTIAL DAMAGES (INCLUDING, BUT NOT LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS OR
//! SERVICES; LOSS OF USE, DATA, OR PROFITS; OR BUSINESS INTERRUPTION) HOWEVER CAUSED AND ON ANY THEORY OF LIABILITY,
//! WHETHER IN CONTRACT, STRICT LIABILITY, OR TORT (INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE USE
//! OF THIS SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE.

const HASH_BITS: u32 = 14;
const HASH_VALUES: usize = 1 << HASH_BITS;
const MAX_DISTANCE: i64 = 0xffff;
const MIN_MARGIN: i64 = 8;
const MAX_LITERAL_BACKLOG: i64 = 400;
const MIN_SRC_SIZE: usize = 8;

#[derive(Clone, Copy, Default)]
struct Entry {
    indices: [i32; 4],
    values: [u32; 4],
}

#[derive(Clone, Copy, Default)]
struct Match {
    m_begin: i64,
    m_end: i64,
    m: i64,
    d: i64,
    k: i64,
}

/// Output with the C code's capacity rule: an emit that would reach `limit` fails and leaves the state as it was.
struct Out {
    buf: Vec<u8>,
    limit: usize,
}

struct State<'a> {
    /// the input followed by 8 zero bytes: the C code reads up to 4 bytes past a literal and past the match end
    src: &'a [u8],
    src_end: i64,
    src_current: i64,
    src_current_end: i64,
    src_literal: i64,
    pending: Match,
    d_prev: i64,
    table: Vec<Entry>,
    out: Out,
}

fn load4(s: &[u8], i: i64) -> u32 {
    let i = i as usize;
    u32::from_le_bytes([s[i], s[i + 1], s[i + 2], s[i + 3]])
}

fn hash3i(i: u32) -> usize {
    let i = i & 0xff_ffff;
    let h = i.wrapping_mul(1 + (1 << 6) + (1 << 12)) >> 12;
    (h as usize) & (HASH_VALUES - 1)
}

fn trailing_zero_bytes(x: u32) -> i64 {
    if x == 0 { 4 } else { (x.trailing_zeros() >> 3) as i64 }
}

fn nmatch4(s: &[u8], i: i64, j: i64) -> i64 {
    trailing_zero_bytes(load4(s, i) ^ load4(s, j))
}

/// lzvn_find_matchN (lzvn_find_match is the same with `n` computed first)
fn find_match_n(s: &State, l_begin: i64, mut m0_begin: i64, mut m_begin: i64, mut n: i64) -> Option<Match> {
    if n < 3 {
        return None;
    }
    let d = m_begin - m0_begin;
    if d <= 0 || d > MAX_DISTANCE {
        return None;
    }
    let mut m_end = m_begin + n;
    while n == 4 && m_end + 4 < s.src_end {
        n = nmatch4(s.src, m_end, m_end - d);
        m_end += n;
    }
    while m0_begin > 0 && m_begin > l_begin && s.src[(m_begin - 1) as usize] == s.src[(m0_begin - 1) as usize] {
        m0_begin -= 1;
        m_begin -= 1;
    }
    let m = m_end - m_begin;
    Some(Match { m_begin, m_end, m, d, k: m - if d < 0x600 { 2 } else { 3 } })
}

/// emit_literal: (L,0,0) instructions. False when the output is full.
fn emit_literal(out: &mut Out, src: &[u8], mut p: usize, mut l: usize) -> bool {
    let start = out.buf.len();
    while l > 15 {
        let x = l.min(271);
        if out.buf.len() + x + 10 >= out.limit {
            out.buf.truncate(start);
            return false;
        }
        out.buf.extend_from_slice(&((0xE0 + ((x - 16) << 8)) as u16).to_le_bytes());
        l -= x;
        out.buf.extend_from_slice(&src[p..p + x]);
        p += x;
    }
    if l > 0 {
        if out.buf.len() + l + 10 >= out.limit {
            out.buf.truncate(start);
            return false;
        }
        out.buf.push((0xE0 + l) as u8);
        out.buf.extend_from_slice(&src[p..p + l]);
    }
    true
}

/// emit: (L,M,D) instructions, M >= 3. False when the output is full.
fn emit(out: &mut Out, src: &[u8], mut p: usize, mut l: usize, mut m: usize, d: usize, d_prev: usize) -> bool {
    let start = out.buf.len();
    macro_rules! full {
        () => {{
            out.buf.truncate(start);
            return false;
        }};
    }
    while l > 15 {
        let x = l.min(271);
        if out.buf.len() + x + 10 >= out.limit {
            full!();
        }
        out.buf.extend_from_slice(&((0xE0 + ((x - 16) << 8)) as u16).to_le_bytes());
        l -= x;
        out.buf.extend_from_slice(&src[p..p + x]);
        p += x;
    }
    if l > 3 {
        if out.buf.len() + l + 10 >= out.limit {
            full!();
        }
        out.buf.push((0xE0 + l) as u8);
        out.buf.extend_from_slice(&src[p..p + l]);
        p += l;
        l = 0;
    }
    let mut x = m.min(10 - 2 * l);
    m -= x;
    x -= 3;
    // the remaining L < 4 literals
    let lit = &src[p..p + l];
    if out.buf.len() + 8 >= out.limit {
        full!();
    }
    if d == d_prev {
        if l == 0 {
            out.buf.push((0xF0 + (x + 3)) as u8);
        } else {
            out.buf.push(((l << 6) + (x << 3) + 6) as u8);
        }
        out.buf.extend_from_slice(lit);
    } else if d < 2048 - 2 * 256 {
        out.buf.push(((d >> 8) + (l << 6) + (x << 3)) as u8);
        out.buf.push((d & 0xFF) as u8);
        out.buf.extend_from_slice(lit);
    } else if d >= (1 << 14) || m == 0 || (x + 3) + m > 34 {
        out.buf.push(((l << 6) + (x << 3) + 7) as u8);
        out.buf.extend_from_slice(&(d as u16).to_le_bytes());
        out.buf.extend_from_slice(lit);
    } else {
        x += m;
        m = 0;
        out.buf.push((0xA0 + (x >> 2) + (l << 3)) as u8);
        out.buf.extend_from_slice(&((d << 2 | (x & 3)) as u16).to_le_bytes());
        out.buf.extend_from_slice(lit);
    }
    while m > 15 {
        if out.buf.len() + 2 >= out.limit {
            full!();
        }
        let x = m.min(271);
        out.buf.extend_from_slice(&((0xf0 + ((x - 16) << 8)) as u16).to_le_bytes());
        m -= x;
    }
    if m > 0 {
        if out.buf.len() + 1 >= out.limit {
            full!();
        }
        out.buf.push((0xF0 + m) as u8);
    }
    true
}

impl State<'_> {
    fn emit_match(&mut self, m: Match) -> bool {
        let l = (m.m_begin - self.src_literal) as usize;
        if !emit(&mut self.out, self.src, self.src_literal as usize, l, m.m as usize, m.d as usize, self.d_prev as usize) {
            return false;
        }
        self.d_prev = m.d;
        self.src_literal = m.m_end;
        true
    }

    fn emit_literal(&mut self, n: i64) -> bool {
        if !emit_literal(&mut self.out, self.src, self.src_literal as usize, n as usize) {
            return false;
        }
        self.src_literal += n;
        true
    }

    fn init_table(&mut self) {
        let index: i64 = 0; // max(-MAX_DISTANCE, src_begin) with src_begin 0
        let value = load4(self.src, index);
        let e = Entry { indices: [index as i32; 4], values: [value; 4] };
        self.table = vec![e; HASH_VALUES];
    }

    fn better(best: &mut Match, c: Match) {
        if c.k > best.k || (c.k == best.k && c.m_end > best.m_end + 1) {
            *best = c;
        }
    }

    fn encode(&mut self) {
        while self.src_current < self.src_current_end {
            let vi = load4(self.src, self.src_current);
            let h = hash3i(vi);
            let e = self.table[h];
            let updated = Entry {
                indices: [self.src_current as i32, e.indices[0], e.indices[1], e.indices[2]],
                values: [vi, e.values[0], e.values[1], e.values[2]],
            };
            'emit: {
                if self.src_current < self.src_literal {
                    break 'emit;
                }
                let mut incoming = Match::default();
                for k in 0..4 {
                    let ik = e.indices[k] as i64;
                    let nk = trailing_zero_bytes(e.values[k] ^ vi);
                    if let Some(m1) = find_match_n(self, self.src_literal, ik, self.src_current, nk) {
                        Self::better(&mut incoming, m1);
                    }
                }
                if self.d_prev != 0 {
                    let m0 = self.src_current - self.d_prev;
                    let n = nmatch4(self.src, self.src_current, m0);
                    if let Some(mut m1) = find_match_n(self, self.src_literal, m0, self.src_current, n) {
                        m1.k = m1.m - 1;
                        Self::better(&mut incoming, m1);
                    }
                }
                if incoming.m == 0 {
                    if self.src_current - self.src_literal >= MAX_LITERAL_BACKLOG {
                        if self.pending.m != 0 {
                            if !self.emit_match(self.pending) {
                                return;
                            }
                            self.pending = Match::default();
                        } else if !self.emit_literal(271) {
                            return;
                        }
                    }
                    break 'emit;
                }
                if self.pending.m == 0 {
                    self.pending = incoming;
                } else if self.pending.m_end <= incoming.m_begin {
                    if !self.emit_match(self.pending) {
                        return;
                    }
                    self.pending = incoming;
                } else {
                    if incoming.k > self.pending.k {
                        self.pending = incoming;
                    }
                    if !self.emit_match(self.pending) {
                        return;
                    }
                    self.pending = Match::default();
                }
            }
            self.table[h] = updated;
            self.src_current += 1;
        }
    }
}

/// lzvn_encode_buffer: the LZVN stream (end-of-stream marker included) for `src`, or None if it would not fit in
/// `dst_size` bytes.
pub fn encode(src: &[u8], dst_size: usize) -> Option<Vec<u8>> {
    if dst_size < 8 || src.len() > u32::MAX as usize {
        return None;
    }
    let mut padded = Vec::with_capacity(src.len() + 8);
    padded.extend_from_slice(src);
    padded.extend_from_slice(&[0u8; 8]);
    let mut s = State {
        src: &padded,
        src_end: src.len() as i64,
        src_current: 0,
        src_current_end: 0,
        src_literal: 0,
        pending: Match::default(),
        d_prev: 0,
        table: Vec::new(),
        // 8 bytes kept for the end-of-stream marker
        out: Out { buf: Vec::with_capacity(dst_size), limit: dst_size - 8 },
    };
    if src.len() >= MIN_SRC_SIZE {
        s.src_current_end = src.len() as i64 - MIN_MARGIN;
        s.init_table();
        s.encode();
    }
    let rest = s.src_end - s.src_literal;
    s.emit_literal(rest);
    if s.src_literal != s.src_end || s.out.buf.len() + 8 > dst_size {
        return None;
    }
    // end of stream: the 0x06 command, padded to 8 bytes
    s.out.buf.extend_from_slice(&[0x06, 0, 0, 0, 0, 0, 0, 0]);
    Some(s.out.buf)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn roundtrip(data: &[u8]) {
        let z = encode(data, data.len() + data.len() / 2 + 64).expect("fits");
        let back = crate::codec::lzvn_raw(&z, data.len()).expect("decodes");
        assert_eq!(back, data);
    }

    #[test]
    fn round_trips() {
        roundtrip(b"");
        roundtrip(b"abc");
        roundtrip(b"hello hello hello hello hello hello hello");
        let mut x = Vec::new();
        let mut v: u32 = 1;
        for i in 0..200_000u32 {
            v = v.wrapping_mul(1_103_515_245).wrapping_add(12345);
            // runs, repeats at varied distances and noise
            x.push(if i % 7 == 0 { (v >> 24) as u8 } else { (i / 13) as u8 });
        }
        for len in [1, 7, 8, 9, 100, 4096, 65536, 65535, 70_000, 200_000] {
            roundtrip(&x[..len]);
        }
        // compresses repetitive data well
        let rep: Vec<u8> = b"0123456789abcdef".iter().cycle().take(65536).copied().collect();
        assert!(encode(&rep, 65536).unwrap().len() < 1024);
    }

    #[test]
    fn incompressible_does_not_fit() {
        let mut v: u64 = 7;
        let noise: Vec<u8> = (0..65536)
            .map(|_| {
                v ^= v << 13;
                v ^= v >> 7;
                v ^= v << 17;
                v as u8
            })
            .collect();
        assert!(encode(&noise, noise.len()).is_none());
    }
}
