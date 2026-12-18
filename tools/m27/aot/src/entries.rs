//! Which arm function entries x86 code can land on, and where each one sends it.
//!
//! The arm code stays mapped, and a function pointer keeps its arm address: x86 code that calls one runs the jump
//! link.rs writes over the entry. A function of 4 bytes (a lone `b`) only has room for a `jmp rel8` to a free slot
//! nearby, and in a long run of them there is none. Everything that yields the address of such an entry has to yield
//! its stub instead: data pointers, relative pointers, exports and init offsets (link.rs) and the addresses code
//! computes (here, emitted by lift.rs). Left alone, the x86 caller executes arm bytes and dies of SIGILL
//! (NotificationCenter and searchpartyuseragent, closures passed to Combine and XPC).

use crate::cfg::{writes, Program, Unit};
use crate::decode::{Insn, LogOp, SP, ZR};
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// Where the short entries go: `trampolines` are (entry, free slot in `jmp rel8` range), `noroom` has none.
#[derive(Default)]
pub struct Plan {
    pub trampolines: Vec<(u64, u64)>,
    pub noroom: BTreeSet<u64>,
}

/// `patch`: function starts with the bytes available at each; `data`: ranges inside code that are read at run time.
pub fn plan(patch: &[(u64, u64)], data: &[(u64, u64)]) -> Plan {
    // The arm bytes after the 5 of a `jmp rel32` are never executed: 5-byte slots for the short entries.
    let mut slots: BTreeSet<u64> = BTreeSet::new();
    for &(f, size) in patch.iter().filter(|p| p.1 >= 5) {
        let mut s = f + 5;
        while s + 5 <= f + size {
            if !data.iter().any(|&(a, b)| s < b && a < s + 5) {
                slots.insert(s);
            }
            s += 5;
        }
    }
    let mut out = Plan::default();
    for &(f, _) in patch.iter().filter(|p| p.1 < 5) {
        let lo = (f + 2).saturating_sub(128);
        let hi = f + 2 + 127;
        let below = slots.range(lo..=f).next_back().copied();
        let above = slots.range(f..=hi.saturating_sub(4)).next().copied();
        let slot = match (below, above) {
            (Some(b), Some(a)) => Some(if f - b <= a - f { b } else { a }),
            (b, a) => b.or(a),
        };
        match slot {
            Some(s) => {
                slots.remove(&s);
                out.trampolines.push((f, s));
            }
            None => {
                out.noroom.insert(f);
            }
        }
    }
    out
}

/// The addresses of `noroom` entries that code computes.
#[derive(Default, Clone)]
pub struct CodeRefs {
    /// instruction -> the arm address its result stands for. lift.rs emits that address outright, or the stub's if it
    /// is an entry without room. Also holds sums on top of such an entry, whose register no longer has the arm address.
    pub sites: HashMap<u64, u64>,
    /// places where the page of such an entry is used in a way that is not followed here. If an address built there
    /// reaches x86 code, the entry's `ud2` sends it on (rt/aot_rt.c aot_sigill).
    pub untracked: BTreeSet<u64>,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum V {
    /// not reached yet
    Unset,
    Unk,
    /// `adrp` result
    Page(u64),
    /// complete address (`adr`, or a page plus an offset)
    Addr(u64),
    /// the page of an entry without room on one path, something else on another
    Lost,
}

type Regs = [V; 31];

struct Walk<'a> {
    p: &'a Program,
    noroom: &'a BTreeSet<u64>,
    refs: CodeRefs,
}

impl Walk<'_> {
    fn risky(&self, v: V) -> bool {
        match v {
            V::Page(p) => self.noroom.range(p..p + 0x1000).next().is_some(),
            V::Lost => true,
            _ => false,
        }
    }

    fn join(&self, a: V, b: V) -> V {
        match (a, b) {
            (a, b) if a == b => a,
            (V::Unset, x) | (x, V::Unset) => x,
            (a, b) if self.risky(a) || self.risky(b) => V::Lost,
            _ => V::Unk,
        }
    }

    /// One instruction; with `note`, records what it does with the addresses looked for.
    fn step(&mut self, a: u64, ins: &Insn, r: &mut Regs, note: bool) {
        let get = |r: &Regs, n: u8| if n < 31 { r[n as usize] } else { V::Unk };
        let (mut res, mut rd) = (None, ZR);
        let mut escapes: Vec<V> = vec![];
        match *ins {
            Insn::Adrp { rd: d, imm } => (res, rd) = (Some(V::Page(((a & !0xfff) as i64 + imm) as u64)), d),
            Insn::Adr { rd: d, imm } => (res, rd) = (Some(V::Addr((a as i64 + imm) as u64)), d),
            Insn::AddSubImm { sf: true, sub, set: false, rd: d, rn, imm } if d != SP && rn != SP => {
                let base = get(r, rn);
                let off = |c: u64| if sub { c.wrapping_sub(imm as u64) } else { c.wrapping_add(imm as u64) };
                rd = d;
                res = Some(match base {
                    V::Page(c) | V::Addr(c) => {
                        // the register holds a stub's address, not `c`, when `c` is a complete address without room
                        if note && (self.noroom.contains(&off(c)) || matches!(base, V::Addr(c) if self.noroom.contains(&c))) {
                            self.refs.sites.insert(a, off(c));
                        }
                        V::Addr(off(c))
                    }
                    V::Unset => V::Unset,
                    v => {
                        escapes.push(v);
                        V::Unk
                    }
                });
            }
            Insn::LogSh { sf: true, op: LogOp::Orr, inv: false, rd: d, rn: ZR, rm, amt: 0, .. } => (res, rd) = (Some(get(r, rm)), d),
            Insn::St { rt, .. } => escapes.push(get(r, rt)),
            Insn::Stp { rt, rt2, .. } => escapes.extend([get(r, rt), get(r, rt2)]),
            Insn::AddSubSh { rn, rm, .. } | Insn::AddSubExt { rn, rm, .. } | Insn::LogSh { rn, rm, .. } | Insn::Csel { rn, rm, .. } => {
                escapes.extend([get(r, rn), get(r, rm)])
            }
            Insn::LogImm { rn, .. } => escapes.push(get(r, rn)),
            _ => {}
        }
        if note {
            if let (Insn::Adr { .. }, Some(V::Addr(t))) = (ins, res) {
                if self.noroom.contains(&t) {
                    self.refs.sites.insert(a, t);
                }
            }
            if escapes.iter().any(|&v| self.risky(v)) {
                self.refs.untracked.insert(a);
            }
        }
        let mut w = vec![];
        writes(ins, &mut w);
        for d in w {
            if d < 31 {
                r[d as usize] = V::Unk;
            }
        }
        if let Some(v) = res {
            if rd < 31 {
                r[rd as usize] = v;
            }
        }
        if matches!(ins, Insn::Bl { .. } | Insn::Blr { .. }) {
            r[..19].fill(V::Unk);
            r[30] = V::Unk;
        }
    }

    fn unit(&mut self, u: &Unit) {
        // only units that form an address near such an entry
        let near = u.addrs.iter().any(|&a| match self.p.insns[&a].1 {
            Insn::Adrp { imm, .. } => self.risky(V::Page(((a & !0xfff) as i64 + imm) as u64)),
            Insn::Adr { imm, .. } => self.noroom.contains(&((a as i64 + imm) as u64)),
            _ => false,
        });
        if !near {
            return;
        }
        let here = |a: u64| self.p.unit_of.get(&a) == Some(&u.id);
        // state at each block start; a landing pad or an unresolved jump's target starts with nothing known
        let mut at: BTreeMap<u64, Regs> = BTreeMap::new();
        let open = u.addrs.iter().any(|a| matches!(self.p.insns[a].1, Insn::Br { .. }) && !self.p.resolved.contains_key(a));
        for &l in &u.labels {
            let known = !open && !u.entries.contains(&l) && !self.p.eh.pads.contains(&l);
            at.insert(l, [if known { V::Unset } else { V::Unk }; 31]);
        }
        let mut work: BTreeSet<u64> = u.labels.clone();
        // the first pass visits every block once; after that only blocks whose entry state changed
        while let Some(b) = work.pop_first() {
            self.block(u, b, &mut at, Some(&mut work), &here);
        }
        for b in at.keys().copied().collect::<Vec<_>>() {
            self.block(u, b, &mut at, None, &here);
        }
    }

    /// Runs the block at `b` from its entry state. With `work`, passes the result on; without, notes the addresses.
    fn block(&mut self, u: &Unit, b: u64, at: &mut BTreeMap<u64, Regs>, mut work: Option<&mut BTreeSet<u64>>, here: &dyn Fn(u64) -> bool) {
        let mut r = at[&b];
        let mut a = b;
        while here(a) {
            let Some(&(_, ins)) = self.p.insns.get(&a) else { return };
            self.step(a, &ins, &mut r, work.is_none());
            let mut to: Vec<u64> = vec![];
            let mut falls = true;
            match ins {
                Insn::B { off } => {
                    to.push((a as i64 + off) as u64);
                    falls = false;
                }
                Insn::Bcond { off, .. } | Insn::Cbz { off, .. } | Insn::Tbz { off, .. } => to.push((a as i64 + off) as u64),
                Insn::Br { .. } => {
                    if let Some(crate::cfg::Resolved::Table(ts)) = self.p.resolved.get(&a) {
                        to.extend(ts);
                    }
                    falls = false;
                }
                Insn::Ret { .. } | Insn::Eret => falls = false,
                _ => {}
            }
            let next = a + 4;
            let ends = falls && u.labels.contains(&next);
            if ends {
                to.push(next);
            }
            if let Some(work) = work.as_deref_mut() {
                for t in to.into_iter().filter(|&t| here(t)) {
                    let Some(old) = at.get(&t).copied() else { continue };
                    let mut new = old;
                    for k in 0..31 {
                        new[k] = self.join(old[k], r[k]);
                    }
                    if new != old {
                        at.insert(t, new);
                        work.insert(t);
                    }
                }
            }
            if !falls || ends {
                return;
            }
            a = next;
        }
    }
}

pub fn code_refs(p: &Program, noroom: &BTreeSet<u64>) -> CodeRefs {
    let mut w = Walk { p, noroom, refs: CodeRefs::default() };
    if !noroom.is_empty() {
        for u in &p.units {
            w.unit(u);
        }
    }
    w.refs
}

/// One node of an exports trie: the payload of a terminal node and the children's edges.
struct Node {
    info: Vec<u8>,
    edges: Vec<(Vec<u8>, usize)>,
}

fn put_uleb(out: &mut Vec<u8>, mut v: u64) {
    loop {
        let b = (v & 0x7f) as u8;
        v >>= 7;
        if v == 0 {
            return out.push(b);
        }
        out.push(b | 0x80);
    }
}

/// `trie` with every export that names a key of `stubs` (both are offsets from the image base) moved to its value,
/// and how many there were.
pub fn retarget_exports(trie: &[u8], stubs: &HashMap<u64, u64>) -> Result<(Vec<u8>, usize), String> {
    if trie.is_empty() || stubs.is_empty() {
        return Ok((trie.to_vec(), 0));
    }
    let bad = || "exports trie: runs past its end".to_string();
    let uleb = |p: usize| if p < trie.len() && trie[p..].iter().take(10).any(|b| b & 0x80 == 0) { Ok(crate::macho::uleb(trie, p)) } else { Err(bad()) };
    let mut moved = 0;
    let mut nodes: Vec<Node> = vec![];
    let mut index: HashMap<usize, usize> = HashMap::from([(0, 0)]);
    let mut order = vec![0usize];
    let mut k = 0;
    while k < order.len() {
        let (size, p) = uleb(order[k])?;
        let end = p + size as usize;
        let mut info = trie.get(p..end).ok_or_else(bad)?.to_vec();
        if size > 0 {
            let (flags, q) = uleb(p)?;
            // a regular or thread-local symbol of this image; re-exports and absolute symbols carry no entry
            if flags & 0x08 == 0 && flags & 3 != 2 {
                let (addr, q) = uleb(q)?;
                if let Some(&to) = stubs.get(&addr) {
                    let mut n = vec![];
                    put_uleb(&mut n, flags);
                    put_uleb(&mut n, to);
                    n.extend_from_slice(trie.get(q..end).ok_or_else(bad)?);
                    info = n;
                    moved += 1;
                }
            }
        }
        let mut edges = vec![];
        let mut p = end + 1;
        for _ in 0..*trie.get(end).ok_or_else(bad)? {
            let len = trie.get(p..).and_then(|t| t.iter().position(|&b| b == 0)).ok_or_else(bad)?;
            let edge = trie[p..p + len].to_vec();
            let (off, q) = uleb(p + len + 1)?;
            p = q;
            let next = order.len();
            let id = *index.entry(off as usize).or_insert(next);
            if id == next {
                order.push(off as usize);
            }
            edges.push((edge, id));
        }
        nodes.push(Node { info, edges });
        k += 1;
    }
    if moved == 0 {
        return Ok((trie.to_vec(), 0));
    }
    // node offsets are ULEBs inside the nodes themselves: lay the trie out until no offset moves
    let mut at = vec![0u64; nodes.len()];
    loop {
        let mut out = vec![];
        let mut now = vec![];
        for n in &nodes {
            now.push(out.len() as u64);
            put_uleb(&mut out, n.info.len() as u64);
            out.extend_from_slice(&n.info);
            out.push(n.edges.len() as u8);
            for (e, to) in &n.edges {
                out.extend_from_slice(e);
                out.push(0);
                put_uleb(&mut out, at[*to]);
            }
        }
        if now == at {
            return Ok((out, moved));
        }
        at = now;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cfg::tests::image;

    const CODE: u64 = 0x1_0000_0100; // where image() puts the code
    const RET: u32 = 0xd65f_03c0;
    const ADRP_X8: u32 = 0x9000_0008; // adrp x8, the page of CODE (0x100000000)

    fn b(words: i64) -> u32 {
        0x1400_0000 | (words as u32 & 0x03ff_ffff)
    }
    fn adr(rd: u32, bytes: i64) -> u32 {
        0x1000_0000 | ((bytes as u32 & 3) << 29) | ((bytes as u32 >> 2 & 0x7ffff) << 5) | rd
    }
    fn add(rd: u32, rn: u32, imm: u32) -> u32 {
        0x9100_0000 | imm << 10 | rn << 5 | rd
    }

    /// The sites (instruction index -> address as an offset from CODE) and untracked indices, with the entries at the
    /// instruction indices `noroom` without room.
    fn refs(code: &[u32], noroom: &[u64]) -> (Vec<(u64, i64)>, Vec<u64>) {
        let m = image(code);
        let p = Program::build(&m);
        let r = code_refs(&p, &noroom.iter().map(|i| CODE + 4 * i).collect());
        let mut s: Vec<_> = r.sites.iter().map(|(&a, &t)| ((a - CODE) / 4, t as i64 - CODE as i64)).collect();
        s.sort();
        (s, r.untracked.iter().map(|a| (a - CODE) / 4).collect())
    }

    #[test]
    fn short_entries_take_the_nearest_slot_until_none_is_in_range() {
        // a 12-byte function (one slot at +5), then 60 thunks of 4 bytes
        let mut patch = vec![(0x1000, 12)];
        patch.extend((0..60).map(|i| (0x100c + 4 * i, 4)));
        let p = plan(&patch, &[]);
        assert_eq!(p.trampolines, vec![(0x100c, 0x1005)]);
        assert_eq!(p.noroom.len(), 59);
        // a slot inside data that is read at run time is not free
        assert!(plan(&patch, &[(0x1006, 0x1008)]).trampolines.is_empty());
        // nor is one out of the reach of a `jmp rel8`
        assert_eq!(plan(&[(0x1000, 12), (0x1000 + 5 + 127, 4)], &[]).noroom.len(), 1);
    }

    #[test]
    fn adr_and_page_plus_offset() {
        // 0: adr x0, 5   1: adrp x8   2: add x0, x8, 5   3: ret   5: the entry
        assert_eq!(refs(&[adr(0, 20), ADRP_X8, add(0, 8, 0x114), RET, RET, b(-1)], &[5]), (vec![(0, 20), (2, 20)], vec![]));
        // another address on the same page stays what it was
        assert_eq!(refs(&[ADRP_X8, add(0, 8, 0x110), RET, RET, RET, b(-1)], &[5]), (vec![], vec![]));
    }

    #[test]
    fn page_kept_across_blocks() {
        // 0: adrp x8   1: cbz x0, 4   2: add x0, x8, 6   3: ret   4: add x0, x8, 6   5: ret   6: the entry
        let cbz = 0xb400_0060; // cbz x0, +3 instructions
        assert_eq!(refs(&[ADRP_X8, cbz, add(0, 8, 0x118), RET, add(0, 8, 0x118), RET, b(-1)], &[6]), (vec![(2, 24), (4, 24)], vec![]));
    }

    #[test]
    fn page_lost_at_a_join_is_reported() {
        // x8 is the page on one path and x1 on the other: the sum at 3 is not known
        // 0: adrp x8   1: cbz x0, 3   2: mov x8, x1   3: add x0, x8, 5   4: ret   5: the entry
        let (cbz, mov) = (0xb400_0040, 0xaa01_03e8);
        assert_eq!(refs(&[ADRP_X8, cbz, mov, add(0, 8, 0x114), RET, b(-1)], &[5]), (vec![], vec![3]));
    }

    #[test]
    fn page_stored_is_reported() {
        let str_x8 = 0xf81f_0fe8; // str x8, [sp, #-16]!
        assert_eq!(refs(&[ADRP_X8, str_x8, RET, b(-1)], &[3]).1, vec![1]);
    }

    #[test]
    fn sum_on_top_of_such_an_entry() {
        // the register at 1 holds a stub's address, not the arm one: the sum has to be its own constant
        // 0: adr x8, 4   1: add x0, x8, #0x10 (no entry there)   2: add x1, x8, #4 (entry 5)
        let code = [adr(8, 16), add(0, 8, 0x10), add(1, 8, 4), RET, b(-1), b(-2)];
        assert_eq!(refs(&code, &[4, 5]).0, vec![(0, 16), (1, 32), (2, 20)]);
    }

    #[test]
    fn exports_move_to_their_stubs() {
        // root -"_a"-> { -"b"-> 0x10 (kept), -"c"-> 0x20 (moved) }
        let mut t = vec![0u8, 1, b'_', b'a', 0, 6];
        t.extend([0, 2, b'b', 0, 14, b'c', 0, 18]); // at 6
        t.extend([2, 0, 0x10, 0]); // at 14
        t.extend([2, 0, 0x20, 0]); // at 18
        let find = |t: &[u8], name: &str| -> u64 {
            let (mut at, mut rest) = (0usize, name.as_bytes());
            loop {
                let (n, p) = crate::macho::uleb(t, at);
                if rest.is_empty() {
                    let (_, q) = crate::macho::uleb(t, p);
                    return crate::macho::uleb(t, q).0;
                }
                let mut p = p + n as usize;
                let count = t[p];
                p += 1;
                let mut next = None;
                for _ in 0..count {
                    let len = t[p..].iter().position(|&b| b == 0).unwrap();
                    let (off, q) = crate::macho::uleb(t, p + len + 1);
                    if rest.starts_with(&t[p..p + len]) {
                        next = Some((off as usize, len));
                    }
                    p = q;
                }
                let (off, len) = next.expect("no such export");
                (at, rest) = (off, &rest[len..]);
            }
        };
        assert_eq!((find(&t, "_ab"), find(&t, "_ac")), (0x10, 0x20));
        let (out, n) = retarget_exports(&t, &HashMap::from([(0x20, 0x1234_5678)])).unwrap();
        assert_eq!((n, find(&out, "_ab"), find(&out, "_ac")), (1, 0x10, 0x1234_5678));
        assert_eq!(retarget_exports(&t, &HashMap::from([(0x30, 1)])).unwrap(), (t.clone(), 0));
        assert!(retarget_exports(&t[..8], &HashMap::from([(0x20, 1)])).is_err(), "a trie that ends early");
    }
}
