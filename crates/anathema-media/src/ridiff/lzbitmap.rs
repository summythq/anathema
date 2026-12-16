//! Portable LZBITMAP encoder (`ZBM\x09` streams, decmpfs type 14 chunks), the counterpart of
//! `codec::lzbitmap`. It writes the format the decoder reads, it does not reproduce Apple's
//! encoder bit for bit (that one is a heuristic; the system's, where there is one, is used in
//! preference by the applier).
//!
//! Format, as the decoder implies it. A stream is `"ZBM\x09"`, chunks, and a 6 byte end chunk
//! (`06 00 00 00 00 00`). A chunk covers up to 0x8000 bytes of output and is
//!
//! ```text
//! u24 len  u24 dlen  u24 off1  u24 off2  u24 off3      15 byte header (len counts all of it)
//! literal bytes                                        from byte 15, in output order
//! period bytes   (at off1)   LE 1 or 2 bytes per period change
//! bitmap bytes   (at off2)   one per group coded inline
//! nibbles        (at off3)   one code per group of 8 output bytes, low nibble first
//! 12 x (8 bit bitmap, 2 bit period size), bit packed LSB first, then 2 zero bytes   17 bytes
//! ```
//!
//! A chunk with `len == dlen + 6` is stored (the data follows the 6 byte header). Output is cut
//! into groups of 8 bytes. Each group has a bitmap (bit i set: byte i is the next literal; clear:
//! byte i equals the byte `period` before it, taken from the whole stream so far, so a copy may
//! reach into the previous chunk) and a period size `pb` (0: keep the period, 1 or 2: a new
//! period follows as that many LE bytes). The period starts at 8 in every chunk. The nibble is
//! 0..=2 for an inline group (its `pb` is the nibble, the bitmap byte comes from the bitmap
//! stream) or 3..=14 for one of the 12 (bitmap, pb) pairs of the chunk's table. After a nibble
//! the decoder looks at the next one when more than 8 bytes are left: `0xf` means the nibble is
//! repeated 4 + (sum of the following nibbles, continuing while a nibble is `0xf`) times, anything
//! else is the next code.
//!
//! The search, per 32 KiB chunk and a few hundred times cheaper than it sounds. Every group gets
//! candidate periods: all of 1..=255 (one 8 byte compare each), the best ones over the next
//! [`WINDOW`] groups, hash chain hits on 4 byte anchors for longer ones, and periods pointing at
//! the start of the longest zero runs behind it (Apple's encoder leans on those: such a period
//! keeps matching the zeros of sparse data for as long as the run lasts). A beam search then
//! walks the groups, each state being "the cheapest way to code everything so far with this
//! period last", priced by literals, period bytes, and whether the group's (bitmap, period size)
//! pair is in the chunk's table of 12. The table is rebuilt from the winning path and the search
//! repeated. This runs for a few penalties on period changes and the smallest chunk wins.
//! On the dyld caches and `aot_shared_cache` forks of the rosetta cryptex it comes out about 4 to
//! 7% smaller than `libcompression`'s encoder.

const CHUNK: usize = 0x8000;
const MAX_PERIOD: usize = 0xffff;
const HASH_BITS: u32 = 15;
const NIL: u32 = u32::MAX;
const MAPS: usize = 12;
/// Groups looked ahead when scoring a period over a stretch.
const WINDOW: usize = 8;
/// Beam slots kept for long periods (above 255) beyond the cheapest states.
const LONG_SLOTS: usize = 4;

/// Search depth: hash chain length, candidates kept per group, rounds of table fitting, and the
/// extra bits (beyond the bytes it costs) a period change is charged; every penalty is tried and
/// the smallest chunk wins, because what a change really costs (it breaks runs of identical
/// nibbles and pushes bitmaps out of the table) depends on the data.
#[derive(Clone, Copy)]
pub struct Effort {
    chain: usize,
    keep: usize,
    rounds: usize,
    pens: &'static [u32],
}

pub const EFFORTS: [Effort; 3] = [
    Effort { chain: 12, keep: 8, rounds: 2, pens: &[0, 16] },
    Effort { chain: 48, keep: 14, rounds: 3, pens: &[0, 8, 16, 32] },
    Effort { chain: 256, keep: 24, rounds: 4, pens: &[0, 6, 8, 12, 16, 20, 24, 32, 48, 80] },
];

/// Encodes `src` (a whole fork chunk, normally 64 KiB) as one `ZBM\x09` stream.
pub fn encode(src: &[u8]) -> Vec<u8> {
    encode_effort(src, EFFORTS[0])
}

pub fn encode_effort(src: &[u8], effort: Effort) -> Vec<u8> {
    let mut out = Vec::with_capacity(src.len() / 2 + 64);
    out.extend_from_slice(b"ZBM\x09");
    let mut finder = Finder::new(src);
    let mut start = 0;
    while start < src.len() {
        let n = CHUNK.min(src.len() - start);
        let chunk = encode_chunk(src, start, n, &mut finder, effort);
        match chunk {
            Some(c) if c.len() < n + 6 => out.extend_from_slice(&c),
            _ => {
                out.extend_from_slice(&u24(n + 6));
                out.extend_from_slice(&u24(n));
                out.extend_from_slice(&src[start..start + n]);
            }
        }
        start += n;
    }
    out.extend_from_slice(&[6, 0, 0, 0, 0, 0]);
    out
}

fn u24(v: usize) -> [u8; 3] {
    [v as u8, (v >> 8) as u8, (v >> 16) as u8]
}

/// Hash chains over 4 byte sequences of the whole input, filled in position order.
struct Finder<'a> {
    buf: &'a [u8],
    head: Vec<u32>,
    prev: Vec<u32>,
    inserted: usize,
    /// Runs of at least `MIN_ZRUN` zero bytes, `(start, end)`, ascending.
    zruns: Vec<(u32, u32)>,
}

/// Zero runs shorter than this are not worth pointing a period at.
const MIN_ZRUN: usize = 24;

impl<'a> Finder<'a> {
    fn new(buf: &'a [u8]) -> Self {
        let mut zruns = Vec::new();
        let mut i = 0;
        while i < buf.len() {
            if buf[i] == 0 {
                let st = i;
                while i < buf.len() && buf[i] == 0 {
                    i += 1;
                }
                if i - st >= MIN_ZRUN {
                    zruns.push((st as u32, i as u32));
                }
            } else {
                i += 1;
            }
        }
        Finder { buf, head: vec![NIL; 1 << HASH_BITS], prev: vec![NIL; buf.len()], inserted: 0, zruns }
    }

    fn hash(&self, p: usize) -> usize {
        let v = u32::from_le_bytes([self.buf[p], self.buf[p + 1], self.buf[p + 2], self.buf[p + 3]]);
        (v.wrapping_mul(0x9E37_79B1) >> (32 - HASH_BITS)) as usize
    }

    /// Makes every position below `upto` (that has 4 bytes after it) findable.
    fn insert_below(&mut self, upto: usize) {
        while self.inserted < upto && self.inserted + 4 <= self.buf.len() {
            let h = self.hash(self.inserted);
            self.prev[self.inserted] = self.head[h];
            self.head[h] = self.inserted as u32;
            self.inserted += 1;
        }
        if self.inserted < upto {
            self.inserted = upto.min(self.buf.len());
        }
    }

    /// Distances above `min_d` to earlier positions that start with the same 4 bytes as `anchor`.
    fn periods(&self, anchor: usize, min_d: usize, depth: usize, out: &mut Vec<u32>) {
        if anchor + 4 > self.buf.len() {
            return;
        }
        let want = &self.buf[anchor..anchor + 4];
        let mut p = self.head[self.hash(anchor)];
        let (mut n, mut steps) = (0, 0);
        while p != NIL && n < depth && steps < depth * 16 {
            let pos = p as usize;
            steps += 1;
            if pos < anchor {
                let d = anchor - pos;
                if d > MAX_PERIOD {
                    break;
                }
                if d > min_d && &self.buf[pos..pos + 4] == want {
                    out.push(d as u32);
                    n += 1;
                }
            }
            p = self.prev[pos];
        }
    }
}

/// The `cap` smallest keys offered, ascending. A key packs, high to low: literal count, period,
/// bitmap, so smaller is better.
struct Top {
    keys: [u64; 32],
    n: usize,
    cap: usize,
}

impl Top {
    fn new(cap: usize) -> Self {
        Top { keys: [0; 32], n: 0, cap: cap.min(32) }
    }
    #[inline]
    fn offer(&mut self, key: u64) {
        if self.n == self.cap {
            if key >= self.keys[self.n - 1] {
                return;
            }
            self.n -= 1;
        }
        let mut i = self.n;
        while i > 0 && self.keys[i - 1] > key {
            self.keys[i] = self.keys[i - 1];
            i -= 1;
        }
        self.keys[i] = key;
        self.n += 1;
    }
}

#[inline]
fn key(lits: u8, p: u32) -> u64 {
    (lits as u64) << 32 | p as u64
}

/// Bitmap of group `s` (first `n` bytes) for period `p`: set = literal.
fn bitmap(buf: &[u8], s: usize, n: usize, p: usize) -> u8 {
    let mut bm = 0u8;
    for i in 0..n {
        if s + i < p || buf[s + i] != buf[s + i - p] {
            bm |= 1 << i;
        }
    }
    bm
}

/// Literal mask of the group `a` (8 bytes, little endian) against the 8 bytes `b` that are one
/// period before it: bit i set when byte i differs. Same as [`bitmap`] for a whole group.
#[inline]
fn lit_mask(a: u64, b: u64) -> u8 {
    const LOW7: u64 = 0x7f7f_7f7f_7f7f_7f7f;
    let x = a ^ b;
    // high bit of every byte: set when the byte of x is not zero
    let nz = (((x & LOW7) + LOW7) | x) & 0x8080_8080_8080_8080;
    // gather the eight high bits into one byte, byte i to bit i
    ((nz >> 7).wrapping_mul(0x0102_0408_1020_4080) >> 56) as u8
}

#[inline]
fn load8(buf: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(buf[at..at + 8].try_into().unwrap_or([0; 8]))
}

fn pb_for(p: u32) -> u8 {
    if p < 256 {
        1
    } else {
        2
    }
}

/// Which (bitmap, pb) pairs are in the chunk's table: `table[pb][bm]`.
struct Table {
    pairs: Vec<(u8, u8)>,
    has: Vec<bool>,
}

impl Table {
    fn new(pairs: &[(u8, u8)]) -> Self {
        let mut has = vec![false; 3 * 256];
        for &(bm, pb) in pairs {
            has[pb as usize * 256 + bm as usize] = true;
        }
        Table { pairs: pairs.to_vec(), has }
    }
    fn contains(&self, bm: u8, pb: u8) -> bool {
        self.has[pb as usize * 256 + bm as usize]
    }
    fn index(&self, bm: u8, pb: u8) -> Option<usize> {
        self.pairs.iter().position(|&x| x == (bm, pb))
    }
}

/// Cost in bits of one group.
fn group_cost(t: &Table, bm: u8, lits: u8, pb: u8) -> u32 {
    4 + 8 * lits as u32 + 8 * pb as u32 + if t.contains(bm, pb) { 0 } else { 8 }
}

/// One group of the chosen path.
#[derive(Clone, Copy)]
struct Pick {
    p: u32,
    bm: u8,
    pb: u8,
}

/// A state of the beam: the best way found to code the groups so far with this period last.
#[derive(Clone, Copy)]
struct St {
    p: u32,
    bm: u8,
    lits: u8,
    /// 0 when the period is the previous group's, else the size code of the new one.
    pb: u8,
    cost: u32,
    back: u16,
}

/// `[p]` = how many of the 8 bytes at `s` differ from the byte `p` before them, for every period
/// 1..=255 (`[0]` is 8). Needs `s >= 255` and 8 bytes from `s`. One byte of the group is compared
/// with the 256 bytes around it at a time, which the compiler turns into vector instructions; the
/// values are the same as counting [`bm_for`] per period.
#[inline]
fn short_literals(buf: &[u8], s: usize) -> [u8; 256] {
    // matches[j] is for period 255 - j
    let mut matches = [0u8; 256];
    for i in 0..8 {
        let b = buf[s + i];
        let mut w = [0u8; 256];
        w.copy_from_slice(&buf[s + i - 255..s + i + 1]);
        for j in 0..256 {
            matches[j] += (w[j] == b) as u8;
        }
    }
    let mut lits = [8u8; 256];
    for p in 1..256 {
        lits[p] = 8 - matches[255 - p];
    }
    lits
}

fn row(lc: &[u8], g: usize) -> &[u8; 256] {
    lc[g * 256..(g + 1) * 256].try_into().expect("a row is 256 wide")
}

#[inline]
fn add_matches(sc: &mut [u16; 256], lits: &[u8; 256]) {
    for p in 0..256 {
        sc[p] += 8 - lits[p] as u16;
    }
}

#[inline]
fn drop_matches(sc: &mut [u16; 256], lits: &[u8; 256]) {
    for p in 0..256 {
        sc[p] -= 8 - lits[p] as u16;
    }
}

/// Bitmap of group `s` for period `p`, fast when it can be.
#[inline]
fn bm_for(buf: &[u8], s: usize, gn: usize, p: u32) -> u8 {
    let p = p as usize;
    if gn == 8 && p <= s {
        lit_mask(load8(buf, s), load8(buf, s - p))
    } else {
        bitmap(buf, s, gn, p)
    }
}

/// Beam search over the groups of a chunk: each group extends the states of the previous one
/// (keeping the period, or changing it) and adds its own best new periods. Returns the cheapest
/// path under the cost model for table `t`; `pen` is the extra bits a period change costs.
#[allow(clippy::too_many_arguments)]
fn run_beam(buf: &[u8], start: usize, n: usize, newc: &[Vec<u32>], t: &Table, pen: u32, keep: usize, seen: &mut [u32], stamp: &mut u32) -> Vec<Pick> {
    let ng = newc.len();
    // the states kept for every group, one after the other; `ends[g]` is where group g's stop
    let mut beams: Vec<St> = Vec::with_capacity(ng * (keep + LONG_SLOTS));
    let mut ends: Vec<usize> = Vec::with_capacity(ng);
    let mut order: Vec<u64> = Vec::with_capacity(96);
    let init = [St { p: 8, bm: 0, lits: 0, pb: 0, cost: 0, back: 0 }];
    let mut cur: Vec<St> = Vec::with_capacity(keep + 32);
    for g in 0..ng {
        let s = start + g * 8;
        let gn = (n - g * 8).min(8);
        let prev: &[St] = if g == 0 { &init } else { &beams[if g == 1 { 0 } else { ends[g - 2] }..ends[g - 1]] };
        let (mut best, mut best_i) = (u32::MAX, 0usize);
        for (i, st) in prev.iter().enumerate() {
            if st.cost < best {
                best = st.cost;
                best_i = i;
            }
        }
        *stamp += 1;
        cur.clear();
        for (i, st) in prev.iter().enumerate() {
            seen[st.p as usize] = *stamp;
            let bm = bm_for(buf, s, gn, st.p);
            let lits = bm.count_ones() as u8;
            let same = st.cost + group_cost(t, bm, lits, 0);
            let change = best + group_cost(t, bm, lits, pb_for(st.p)) + pen;
            if same <= change {
                cur.push(St { p: st.p, bm, lits, pb: 0, cost: same, back: i as u16 });
            } else {
                cur.push(St { p: st.p, bm, lits, pb: pb_for(st.p), cost: change, back: best_i as u16 });
            }
        }
        for &p in &newc[g] {
            if seen[p as usize] == *stamp {
                continue;
            }
            seen[p as usize] = *stamp;
            let bm = bm_for(buf, s, gn, p);
            let lits = bm.count_ones() as u8;
            cur.push(St { p, bm, lits, pb: pb_for(p), cost: best + group_cost(t, bm, lits, pb_for(p)) + pen, back: best_i as u16 });
        }
        // cheapest first: (cost, literals, period) packed into one number, the index below them.
        // A period appears once, so the order is total.
        order.clear();
        order.extend(cur.iter().enumerate().map(|(i, x)| (x.cost as u64) << 32 | (x.lits as u64) << 24 | (x.p as u64) << 8 | i as u64));
        order.sort_unstable();
        // A long period pays for its change up front and earns it back over the following
        // groups, so a few of them are protected from being pruned by the cheaper short ones.
        let mut kept_long = 0;
        for (r, &k) in order.iter().enumerate() {
            let st = cur[(k & 0xff) as usize];
            if r < keep {
                kept_long += usize::from(st.p > 255);
                beams.push(st);
            } else if st.p > 255 && kept_long < LONG_SLOTS {
                kept_long += 1;
                beams.push(st);
            }
        }
        ends.push(beams.len());
    }
    let mut picks = vec![Pick { p: 8, bm: 0, pb: 0 }; ng];
    let mut idx = 0usize; // sorted: the cheapest state is first
    for g in (0..ng).rev() {
        let st = beams[if g == 0 { 0 } else { ends[g - 1] } + idx];
        picks[g] = Pick { p: st.p, bm: st.bm, pb: st.pb };
        idx = st.back as usize;
    }
    picks
}

fn top_pairs(picks: &[Pick]) -> Vec<(u8, u8)> {
    let mut counts = vec![0u32; 3 * 256];
    for k in picks {
        counts[k.pb as usize * 256 + k.bm as usize] += 1;
    }
    let mut v: Vec<(u32, u8, u8)> = counts.iter().enumerate().filter(|(_, &c)| c > 0).map(|(i, &c)| (c, (i % 256) as u8, (i / 256) as u8)).collect();
    v.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)).then(a.2.cmp(&b.2)));
    let mut pairs: Vec<(u8, u8)> = v.iter().take(MAPS).map(|&(_, bm, pb)| (bm, pb)).collect();
    for fill in [(0u8, 0u8), (1, 0), (255, 0), (128, 0), (0, 1), (0, 2), (3, 0), (7, 0), (15, 0), (2, 0), (4, 0), (6, 0)] {
        if pairs.len() >= MAPS {
            break;
        }
        if !pairs.contains(&fill) {
            pairs.push(fill);
        }
    }
    pairs
}

fn encode_chunk(buf: &[u8], start: usize, n: usize, finder: &mut Finder, effort: Effort) -> Option<Vec<u8>> {
    let ng = n.div_ceil(8);
    // New periods worth trying at each group, found once: the best for the group itself, and the
    // best over the next WINDOW groups (a period that holds for a stretch is worth a change even
    // when it is not the best for its first group).
    let mut newc: Vec<Vec<u32>> = Vec::with_capacity(ng);
    let mut raw: Vec<u32> = Vec::new();
    // literals per (group, short period)
    let mut lc = vec![8u8; ng * 256];
    let (mut zi, mut ztop): (usize, Vec<(u32, u32)>) = (0, Vec::new());
    for g in 0..ng {
        let s = start + g * 8;
        let gn = (n - g * 8).min(8);
        // Periods above 255 come from the hash chains.
        raw.clear();
        finder.insert_below(s);
        finder.periods(s, 255, effort.chain, &mut raw);
        if gn > 4 {
            finder.insert_below(s + 4);
            finder.periods(s + 4, 255, effort.chain, &mut raw);
        }
        // The longest zero runs behind this group: a period that points at the start of one keeps
        // matching zeros for as long as the run lasts, whatever the data in between.
        while zi < finder.zruns.len() && finder.zruns[zi].1 as usize <= s {
            let (zs, ze) = finder.zruns[zi];
            let len = ze - zs;
            let at = ztop.partition_point(|&(l, _)| l >= len);
            ztop.insert(at, (len, zs));
            ztop.truncate(2 + effort.keep / 6);
            zi += 1;
        }
        let zero_from = raw.len();
        for &(_, zs) in &ztop {
            let d = s - zs as usize;
            if d > 255 && d <= MAX_PERIOD {
                raw.push(d as u32);
            }
        }
        let mut top = Top::new(effort.keep);
        // Every short period, exhaustively: this is where most of the gain is.
        if gn == 8 && s >= 255 {
            let lits = short_literals(buf, s);
            for p in 1..=255usize {
                lc[g * 256 + p] = lits[p];
                top.offer(key(lits[p], p as u32));
            }
        } else {
            for p in 1..=255.min(s) {
                let bm = bm_for(buf, s, gn, p as u32);
                let l = bm.count_ones() as u8;
                lc[g * 256 + p] = l;
                top.offer(key(l, p as u32));
            }
        }
        for &p in &raw {
            let bm = bm_for(buf, s, gn, p);
            top.offer(key(bm.count_ones() as u8, p));
        }
        let mut list: Vec<u32> = top.keys[..top.n].iter().map(|&k| k as u32).collect();
        // the zero run periods are in the running whatever their rank
        for &p in &raw[zero_from..] {
            if !list.contains(&p) {
                list.push(p);
            }
        }
        newc.push(list);
    }
    {
        // matches over the window, slid along the groups; a row of `lc` holds 8 for period 0, so it
        // never scores. Whole rows are added and dropped so the loop vectorizes.
        let mut sc = [0u16; 256];
        for g in 0..WINDOW.min(ng) {
            add_matches(&mut sc, row(&lc, g));
        }
        for g in 0..ng {
            if g > 0 {
                drop_matches(&mut sc, row(&lc, g - 1));
                if g + WINDOW - 1 < ng {
                    add_matches(&mut sc, row(&lc, g + WINDOW - 1));
                }
            }
            let mut top = Top::new(effort.keep / 2 + 1);
            // Periods are offered in ascending order, so a later one only enters a full list with a
            // higher score: whole blocks of 16 that stay below that are skipped. `sc[0]` is 0.
            let mut floor = 0u16;
            for (c, block) in sc.chunks_exact(16).enumerate() {
                if block.iter().fold(0, |m, &v| m.max(v)) <= floor {
                    continue;
                }
                for (j, &v) in block.iter().enumerate() {
                    if v > floor {
                        top.offer(((u32::MAX - v as u32) as u64) << 32 | (c * 16 + j) as u64);
                        if top.n == top.cap {
                            floor = (u32::MAX - (top.keys[top.n - 1] >> 32) as u32) as u16;
                        }
                    }
                }
            }
            for &k in &top.keys[..top.n] {
                let p = k as u32;
                if !newc[g].contains(&p) {
                    newc[g].push(p);
                }
            }
        }
    }

    // For each penalty, rounds of: choose the best path for the current table, rebuild the table
    // from it.
    let mut seen = vec![0u32; MAX_PERIOD + 1];
    let mut stamp = 0u32;
    let mut best: Option<Vec<u8>> = None;
    for &pen in effort.pens {
        let mut table = Table::new(&[(0, 0), (255, 0), (1, 0), (128, 0), (0, 1), (0, 2), (3, 0), (7, 0), (15, 0), (2, 0), (4, 0), (6, 0)]);
        for _ in 0..effort.rounds {
            let picks = run_beam(buf, start, n, &newc, &table, pen, effort.keep, &mut seen, &mut stamp);
            let chunk = emit(buf, start, n, &picks, &table);
            if best.as_ref().is_none_or(|b| chunk.len() < b.len()) {
                best = Some(chunk);
            }
            let next = Table::new(&top_pairs(&picks));
            if next.pairs == table.pairs {
                break;
            }
            table = next;
        }
    }
    best
}

fn emit(buf: &[u8], start: usize, n: usize, picks: &[Pick], table: &Table) -> Vec<u8> {
    let mut lits: Vec<u8> = Vec::new();
    let mut m1: Vec<u8> = Vec::new();
    let mut m2: Vec<u8> = Vec::new();
    let mut codes: Vec<u8> = Vec::with_capacity(picks.len());
    for (g, k) in picks.iter().enumerate() {
        let s = start + g * 8;
        let gn = (n - g * 8).min(8);
        let mut bm = k.bm;
        if gn < 8 {
            bm &= (1u8 << gn) - 1;
        }
        for i in 0..gn {
            if bm & (1 << i) != 0 {
                lits.push(buf[s + i]);
            }
        }
        match table.index(bm, k.pb) {
            Some(i) => codes.push(3 + i as u8),
            None => {
                codes.push(k.pb);
                m2.push(bm);
            }
        }
        match k.pb {
            0 => {}
            1 => m1.push(k.p as u8),
            _ => m1.extend_from_slice(&(k.p as u16).to_le_bytes()),
        }
    }
    // Nibbles: runs of 4 or more of one code are written as code, 0xf, count - 4 in base 15.
    let mut nib: Vec<u8> = Vec::with_capacity(codes.len());
    let mut g = 0;
    while g < codes.len() {
        let c = codes[g];
        let mut run = 1;
        while g + run < codes.len() && codes[g + run] == c {
            run += 1;
        }
        // a repeat is only read while more than 8 bytes are left
        let can_repeat = n - g * 8 > 8;
        if run >= 4 && can_repeat {
            nib.push(c);
            nib.push(0xf);
            let mut v = run - 4;
            while v >= 15 {
                nib.push(0xf);
                v -= 15;
            }
            nib.push(v as u8);
        } else {
            nib.extend(std::iter::repeat_n(c, run));
        }
        g += run;
    }
    let mut packed: Vec<u8> = Vec::with_capacity(nib.len() / 2 + 1);
    for pair in nib.chunks(2) {
        packed.push(pair[0] | pair.get(1).map_or(0, |&h| h << 4));
    }
    // The table: 12 x (8 bit bitmap, 2 bit pb), LSB first.
    let mut bits = [0u8; 15];
    for i in 0..MAPS {
        let (bm, pb) = table.pairs.get(i).copied().unwrap_or((0, 0));
        let v = bm as u32 | (pb as u32) << 8;
        for b in 0..10 {
            if v >> b & 1 != 0 {
                let bit = i * 10 + b;
                bits[bit / 8] |= 1 << (bit % 8);
            }
        }
    }
    let off1 = 15 + lits.len();
    let off2 = off1 + m1.len();
    let off3 = off2 + m2.len();
    let len = off3 + packed.len() + 17;
    let mut out = Vec::with_capacity(len);
    out.extend_from_slice(&u24(len));
    out.extend_from_slice(&u24(n));
    out.extend_from_slice(&u24(off1));
    out.extend_from_slice(&u24(off2));
    out.extend_from_slice(&u24(off3));
    out.extend_from_slice(&lits);
    out.extend_from_slice(&m1);
    out.extend_from_slice(&m2);
    out.extend_from_slice(&packed);
    out.extend_from_slice(&bits);
    out.extend_from_slice(&[0, 0]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codec;

    fn rng(seed: &mut u64) -> u64 {
        *seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        *seed >> 33
    }

    fn roundtrip(data: &[u8]) -> usize {
        for e in EFFORTS {
            let enc = encode_effort(data, e);
            assert_eq!(&enc[..4], b"ZBM\x09");
            let dec = codec::lzbitmap(&enc, data.len()).unwrap_or_else(|e| panic!("decode failed for {} bytes: {e:#}", data.len()));
            assert_eq!(dec, data, "roundtrip of {} bytes", data.len());
        }
        encode(data).len()
    }

    #[test]
    fn fast_mask_matches_the_slow_one() {
        let mut s = 5u64;
        let mut data: Vec<u8> = (0..4096).map(|_| (rng(&mut s) % 3) as u8).collect();
        data.extend((0..4096).map(|_| rng(&mut s) as u8));
        for p in [1usize, 2, 3, 7, 8, 9, 100, 255] {
            for at in (300..data.len() - 8).step_by(13) {
                assert_eq!(lit_mask(load8(&data, at), load8(&data, at - p)), bitmap(&data, at, 8, p), "at {at} period {p}");
            }
        }
        assert_eq!(lit_mask(0, 0), 0);
        assert_eq!(lit_mask(u64::MAX, 0), 0xff);
        assert_eq!(lit_mask(0x80, 0), 0x01);
        assert_eq!(lit_mask(0x8000_0000_0000_0000, 0), 0x80);
    }

    #[test]
    fn short_literals_matches_the_bitmap() {
        let mut s = 11u64;
        let data: Vec<u8> = (0..3000).map(|i| (rng(&mut s) % if i < 1500 { 3 } else { 251 }) as u8).collect();
        for at in (255..data.len() - 8).step_by(7) {
            let lits = short_literals(&data, at);
            assert_eq!(lits[0], 8);
            for p in 1..256 {
                assert_eq!(u32::from(lits[p]), bitmap(&data, at, 8, p).count_ones(), "at {at} period {p}");
            }
        }
    }

    #[test]
    fn empty_and_tiny() {
        for n in 0..40 {
            let data: Vec<u8> = (0..n).map(|i| (i * 7) as u8).collect();
            roundtrip(&data);
        }
    }

    #[test]
    fn zeros_compress_a_lot() {
        let data = vec![0u8; 65536];
        let n = roundtrip(&data);
        assert!(n < 400, "64 KiB of zeros encoded to {n} bytes");
    }

    #[test]
    fn repeats_and_structure() {
        // text with a long period, a struct array with a short stride, and a copy of earlier data
        let mut data = Vec::new();
        for i in 0..2000u32 {
            data.extend_from_slice(format!("mapping  RW  {:4}MB 0x7FF{:08X} -> 0x7FF{:08X}\n", i % 97, i * 4096, i * 4096 + 0x10000).as_bytes());
        }
        data.truncate(65536);
        let n = roundtrip(&data);
        assert!(n < data.len() / 2, "text encoded to {n}");
        let mut s = 1u64;
        let mut st = Vec::new();
        for i in 0..4000u64 {
            st.extend_from_slice(&(i * 16).to_le_bytes());
            st.extend_from_slice(&(rng(&mut s) & 0xff).to_le_bytes());
        }
        st.truncate(65536);
        let n = roundtrip(&st);
        assert!(n < st.len() * 3 / 4, "structs encoded to {n}");
    }

    #[test]
    fn random_data_is_stored() {
        let mut s = 7u64;
        let data: Vec<u8> = (0..65536).map(|_| rng(&mut s) as u8).collect();
        let n = roundtrip(&data);
        // two stored chunks and the end marker
        assert_eq!(n, 4 + 2 * (6 + 32768) + 6);
    }

    #[test]
    fn mixed_sizes() {
        let mut s = 99u64;
        for &len in &[1usize, 7, 8, 9, 63, 64, 65, 1000, 4095, 4096, 32767, 32768, 32769, 40000, 65535, 65536] {
            let mut data = Vec::with_capacity(len);
            while data.len() < len {
                match rng(&mut s) % 4 {
                    0 => data.extend((0..rng(&mut s) % 300).map(|_| rng(&mut s) as u8)),
                    1 => data.extend(std::iter::repeat_n(rng(&mut s) as u8, (rng(&mut s) % 500) as usize)),
                    2 if data.len() > 64 => {
                        let from = (rng(&mut s) as usize) % (data.len() - 32);
                        let l = (rng(&mut s) % 200) as usize;
                        for i in 0..l {
                            let b = data[(from + i).min(data.len() - 1)];
                            data.push(b);
                        }
                    }
                    _ => data.extend_from_slice(b"\x00\x00\x00\x00\x00\x00\x00\x00"),
                }
            }
            data.truncate(len);
            roundtrip(&data);
        }
    }
}
