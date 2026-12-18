//! Code discovery: decode every code section, find function starts, group functions that
//! branch into each other's middles into lifting units, and resolve statically known
//! indirect branches (jump tables, calls through GOT slots).

use crate::decode::{decode, Addr, Insn, Mode, SP, ZR};
use crate::macho::{Fixup, Macho};
use std::collections::{BTreeMap, BTreeSet, HashMap};

#[derive(Clone, Debug)]
pub enum Resolved {
    /// call/jump to an imported function (index into Macho::imports)
    Import(usize),
    /// jump table: list of target addresses
    Table(Vec<u64>),
}

pub struct Unit {
    pub id: usize,
    /// instruction addresses in this unit, ascending
    pub addrs: Vec<u64>,
    /// function starts that are entry points of this unit (entry index = position)
    pub entries: Vec<u64>,
    pub labels: BTreeSet<u64>,
}

pub struct Program {
    pub insns: BTreeMap<u64, (u32, Insn)>,
    pub code: Vec<(u64, u64)>,
    pub starts: BTreeSet<u64>,
    pub units: Vec<Unit>,
    /// function start -> (unit id, entry index)
    pub entry_of: HashMap<u64, (usize, usize)>,
    /// instruction address -> unit id
    pub unit_of: HashMap<u64, usize>,
    /// indirect branch/call instruction address -> what it resolves to
    pub resolved: HashMap<u64, Resolved>,
    /// function starts too small to patch with a 5-byte jmp
    pub tiny: Vec<u64>,
    /// data inside code sections (jump tables, data-in-code): read at run time, so the
    /// linker must not reuse those bytes as trampoline slots
    pub data: Vec<(u64, u64)>,
    /// the binary's exception tables: call sites and their landing pads
    pub eh: crate::eh::EhInfo,
}

fn is_code_sect(flags: u32) -> bool {
    flags & 0x8000_0000 != 0 || flags & 0x400 != 0
}

impl Program {
    pub fn in_code(&self, a: u64) -> bool {
        self.code.iter().any(|&(s, e)| a >= s && a < e)
    }

    pub fn build(m: &Macho) -> Program {
        let mut code = vec![];
        let mut stubs: Vec<(u64, u64, u64)> = vec![];
        for s in m.segs.iter().flat_map(|s| s.sects.iter()) {
            if is_code_sect(s.flags) && s.size > 0 {
                code.push((s.addr, s.addr + s.size));
                if s.ty() == 0x8 && s.reserved2 > 0 {
                    stubs.push((s.addr, s.addr + s.size, s.reserved2 as u64));
                }
                if s.name == "__objc_stubs" {
                    stubs.push((s.addr, s.addr + s.size, 0));
                }
            }
        }
        code.sort();
        let mut insns = BTreeMap::new();
        let dic: Vec<(u64, u64)> = m.data_in_code.clone();
        for &(s, e) in &code {
            let mut a = s;
            while a + 4 <= e {
                if dic.iter().any(|&(ds, dl)| a >= ds && a < ds + dl) {
                    a += 4;
                    continue;
                }
                let w = m.r32(a).unwrap_or(0);
                insns.insert(a, (w, decode(w)));
                a += 4;
            }
        }
        let mut p = Program {
            insns,
            code,
            starts: BTreeSet::new(),
            units: vec![],
            entry_of: HashMap::new(),
            unit_of: HashMap::new(),
            resolved: HashMap::new(),
            tiny: vec![],
            data: dic.iter().map(|&(a, l)| (a, a + l)).collect(),
            eh: crate::eh::EhInfo::parse(m),
        };
        // Function starts.
        let mut starts: BTreeSet<u64> = BTreeSet::new();
        for &f in &m.func_starts {
            if p.in_code(f) {
                starts.insert(f);
            }
        }
        if let Some(e) = m.entryoff {
            starts.insert(m.base + e);
        }
        for &(s, e, sz) in &stubs {
            if sz > 0 {
                let mut a = s;
                while a < e {
                    starts.insert(a);
                    a += sz;
                }
            } else {
                // __objc_stubs: each stub starts with adrp x1
                let mut a = s;
                while a < e {
                    if let Some((w, _)) = p.insns.get(&a) {
                        if w & 0x9f00001f == 0x90000001 {
                            starts.insert(a);
                        }
                    }
                    a += 4;
                }
            }
        }
        for &(s, _) in &p.code {
            starts.insert(s);
        }
        // Rebased pointers into code are entry points too (vtables, blocks, method IMPs).
        for (_, fx) in &m.fixups {
            if let Fixup::Rebase { target, .. } = fx {
                if p.in_code(*target) && target % 4 == 0 {
                    starts.insert(*target);
                }
            }
        }
        // __init_offsets: 32-bit offsets from the image base.
        for s in m.segs.iter().flat_map(|s| s.sects.iter()) {
            if s.ty() == 0x16 {
                for i in 0..s.size / 4 {
                    if let Some(o) = m.r32(s.addr + i * 4) {
                        starts.insert(m.base + o as u64);
                    }
                }
            }
        }
        // bl targets
        let bls: Vec<u64> = p
            .insns
            .iter()
            .filter_map(|(&a, (_, i))| if let Insn::Bl { off } = i { Some((a as i64 + off) as u64) } else { None })
            .collect();
        for t in bls {
            if p.in_code(t) {
                starts.insert(t);
            }
        }
        p.starts = starts;
        p.resolve_indirect(m);
        // jump tables and data-in-code are read at run time: never treat them as functions
        // (an entry jmp patched there would corrupt the data)
        let data = p.data.clone();
        let before = p.starts.len();
        p.starts.retain(|&a| !data.iter().any(|&(s, e)| a >= s && a < e));
        if p.starts.len() != before {
            eprintln!("m27aot: dropped {} function starts inside code data", before - p.starts.len());
        }
        p.make_units();
        p
    }

    fn range_end(&self, s: u64) -> u64 {
        let next = self.starts.range(s + 1..).next().copied();
        let sect_end = self.code.iter().find(|&&(a, e)| s >= a && s < e).map(|x| x.1).unwrap_or(s + 4);
        match next {
            Some(n) if n < sect_end => n,
            _ => sect_end,
        }
    }

    fn make_units(&mut self) {
        let starts: Vec<u64> = self.starts.iter().copied().collect();
        let idx_of: HashMap<u64, usize> = starts.iter().enumerate().map(|(i, &s)| (s, i)).collect();
        let mut parent: Vec<usize> = (0..starts.len()).collect();
        fn find(p: &mut Vec<usize>, x: usize) -> usize {
            let mut r = x;
            while p[r] != r {
                r = p[r];
            }
            let mut y = x;
            while p[y] != r {
                let n = p[y];
                p[y] = r;
                y = n;
            }
            r
        }
        let range_of = |a: u64| -> Option<usize> {
            let s = *self.starts.range(..=a).next_back()?;
            idx_of.get(&s).copied()
        };
        let mut unions = vec![];
        for (ri, &s) in starts.iter().enumerate() {
            let e = self.range_end(s);
            let mut last: Option<&Insn> = None;
            for (&a, (_, ins)) in self.insns.range(s..e) {
                let tgt = match *ins {
                    Insn::B { off } | Insn::Bcond { off, .. } | Insn::Cbz { off, .. } | Insn::Tbz { off, .. } => {
                        Some((a as i64 + off) as u64)
                    }
                    _ => None,
                };
                if let Some(t) = tgt {
                    if self.in_code(t) {
                        if let Some(r2) = range_of(t) {
                            if r2 != ri && starts[r2] != t {
                                unions.push((ri, r2));
                            }
                        }
                    }
                }
                if let Some(Resolved::Table(ts)) = self.resolved.get(&a) {
                    for &t in ts {
                        if let Some(r2) = range_of(t) {
                            if r2 != ri {
                                unions.push((ri, r2));
                            }
                        }
                    }
                }
                last = Some(ins);
            }
            // fallthrough into the next range
            let falls = match last {
                None => false,
                Some(i) => !matches!(
                    i,
                    Insn::B { .. } | Insn::Br { .. } | Insn::Ret { .. } | Insn::Bl { .. } | Insn::Exc { .. } | Insn::Eret
                ),
            };
            if falls && ri + 1 < starts.len() && starts[ri + 1] == e {
                unions.push((ri, ri + 1));
            }
        }
        // A landing pad is entered from its call site by a goto (see lift.rs eh_check), and nothing else
        // may branch to it: keep both in one unit.
        for (&site, &(_, pad)) in &self.eh.sites {
            if let (Some(a), Some(b)) = (range_of(site), range_of(pad)) {
                if a != b && self.insns.contains_key(&pad) {
                    unions.push((a, b));
                }
            }
        }
        for (a, b) in unions {
            let ra = find(&mut parent, a);
            let rb = find(&mut parent, b);
            if ra != rb {
                parent[ra.max(rb)] = ra.min(rb);
            }
        }
        let mut groups: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
        for i in 0..starts.len() {
            let r = find(&mut parent, i);
            groups.entry(r).or_default().push(i);
        }
        for (_, members) in groups {
            let id = self.units.len();
            let mut addrs = vec![];
            let mut entries = vec![];
            for &ri in &members {
                let s = starts[ri];
                let e = self.range_end(s);
                if e - s < 5 {
                    self.tiny.push(s);
                }
                entries.push(s);
                for (&a, _) in self.insns.range(s..e) {
                    addrs.push(a);
                }
            }
            addrs.sort();
            for &a in &addrs {
                self.unit_of.insert(a, id);
            }
            for (k, &s) in entries.iter().enumerate() {
                self.entry_of.insert(s, (id, k));
            }
            self.units.push(Unit { id, addrs, entries, labels: BTreeSet::new() });
        }
        // labels: branch targets inside the unit, entries, table targets, landing pads
        let mut pads: HashMap<usize, Vec<u64>> = HashMap::new();
        for &p in &self.eh.pads {
            if let Some(&u) = self.unit_of.get(&p) {
                pads.entry(u).or_default().push(p);
            }
        }
        for u in 0..self.units.len() {
            let mut labels: BTreeSet<u64> = self.units[u].entries.iter().copied().collect();
            labels.extend(pads.remove(&u).unwrap_or_default());
            for &a in &self.units[u].addrs {
                let (_, ins) = &self.insns[&a];
                if let Insn::B { off } | Insn::Bcond { off, .. } | Insn::Cbz { off, .. } | Insn::Tbz { off, .. } = *ins {
                    let t = (a as i64 + off) as u64;
                    if self.unit_of.get(&t) == Some(&u) {
                        labels.insert(t);
                    }
                }
                if let Some(Resolved::Table(ts)) = self.resolved.get(&a) {
                    for &t in ts {
                        labels.insert(t);
                    }
                }
            }
            self.units[u].labels = labels;
        }
    }

    /// Light forward constant tracking over each start's range to find GOT calls and
    /// jump tables. State is kept across fallthrough only: it is reset at function starts,
    /// after any instruction that does not fall through (b, br, ret, eret) and at every
    /// branch target, where another path with other register values may arrive (ionodecache
    /// loads kIOMasterPortDefault's GOT slot into x8, branches over a block, and the
    /// branch-only block it skipped calls through a different x8: it resolved to the data import).
    fn resolve_indirect(&mut self, m: &Macho) {
        #[derive(Clone, Copy, PartialEq)]
        enum V {
            Unk,
            Const(u64),
            /// value loaded from a bound GOT slot
            Got(usize),
            /// table entry: table base, entry size log2, signed
            Ent { tab: u64, lg: u8, signed: bool },
            /// base + (entry << sh)
            Tgt { base: u64, tab: u64, lg: u8, signed: bool, sh: u8 },
        }
        let starts: Vec<u64> = self.starts.iter().copied().collect();
        let mut res: HashMap<u64, Resolved> = HashMap::new();
        let mut tabs: Vec<(u64, u64)> = vec![];
        let mut joins: BTreeSet<u64> = BTreeSet::new();
        for (&a, (_, ins)) in &self.insns {
            if let Insn::B { off } | Insn::Bcond { off, .. } | Insn::Cbz { off, .. } | Insn::Tbz { off, .. } = *ins {
                joins.insert((a as i64 + off) as u64);
            }
        }
        for &s in &starts {
            let e = self.range_end(s);
            // At a join a register keeps its value if the write that gave it (D) reaches the join on every path: no path
            // from the start or from another write of the register gets there without passing D. A table base loaded
            // before a loop and used in it (Maccy's Sauce: `adrp/add x19, table` before the loop, `ldrb w9, [x19, x23];
            // adr; add; br` inside) stays known; registers the epilogue restores are written again later, so "last
            // write in the function" is not enough.
            let mut wrote: [Vec<u64>; 33] = std::array::from_fn(|_| vec![]);
            let mut defs = vec![];
            for (&a, (_, ins)) in self.insns.range(s..e) {
                defs.clear();
                defs_of(ins, &mut defs);
                for &d in &defs {
                    wrote[d as usize].push(a);
                }
            }
            let mut lastdef: [Option<u64>; 33] = [None; 33];
            let mut bad: HashMap<(usize, u64), std::collections::HashSet<u64>> = HashMap::new();
            let mut r = [V::Unk; 33];
            let get = |r: &[V; 33], n: u8| if n == ZR { V::Const(0) } else { r[n as usize] };
            let mut prev: Option<(u64, bool)> = None; // previous instruction: address, falls through
            for (&a, (_, ins)) in self.insns.range(s..e) {
                if joins.contains(&a) || prev.map_or(false, |(p, falls)| !falls || p + 4 != a) {
                    for k in 0..33 {
                        let keep = r[k] != V::Unk
                            && lastdef[k].map_or(false, |d| {
                                let set = bad.entry((k, d)).or_insert_with(|| {
                                    let mut seeds = vec![s];
                                    seeds.extend(wrote[k].iter().filter(|&&w| w != d).map(|&w| w + 4));
                                    self.reach_avoiding(&seeds, s, e, d)
                                });
                                !set.contains(&a)
                            });
                        if !keep {
                            r[k] = V::Unk;
                        }
                    }
                }
                prev = Some((a, !matches!(ins, Insn::B { .. } | Insn::Br { .. } | Insn::Ret { .. } | Insn::Eret)));
                defs.clear();
                defs_of(ins, &mut defs);
                for &d in &defs {
                    lastdef[d as usize] = Some(a);
                }
                let mut set = |r: &mut [V; 33], n: u8, v: V| {
                    if n != ZR {
                        r[n as usize] = v
                    }
                };
                match *ins {
                    Insn::Adrp { rd, imm } => set(&mut r, rd, V::Const(((a & !0xfff) as i64 + imm) as u64)),
                    Insn::Adr { rd, imm } => set(&mut r, rd, V::Const((a as i64 + imm) as u64)),
                    Insn::AddSubImm { sf: true, sub: false, set: false, rd, rn, imm } => {
                        let v = match get(&r, rn) {
                            V::Const(c) => V::Const(c.wrapping_add(imm as u64)),
                            _ => V::Unk,
                        };
                        set(&mut r, rd, v)
                    }
                    Insn::LogSh { sf: true, op: crate::decode::LogOp::Orr, inv: false, rd, rn: ZR, rm, amt: 0, .. } => {
                        let v = get(&r, rm);
                        set(&mut r, rd, v)
                    }
                    Insn::Ld { size: 3, sext: 0, rt, rn, addr: Addr::Imm { off, mode: Mode::Offset } } if rn != SP => {
                        let v = match get(&r, rn) {
                            V::Const(c) => {
                                let slot = (c as i64 + off) as u64;
                                match m.fixups.get(&slot) {
                                    Some(Fixup::Bind { import, addend: 0 }) => V::Got(*import),
                                    _ => V::Unk,
                                }
                            }
                            _ => V::Unk,
                        };
                        set(&mut r, rt, v)
                    }
                    // `nop; ldr x16, slot; br x16`: what the linker makes of adrp + ldr when the slot is near
                    Insn::Ld { size: 3, sext: 0, rt, addr: Addr::Lit { off }, .. } => {
                        let v = match m.fixups.get(&((a as i64 + off) as u64)) {
                            Some(Fixup::Bind { import, addend: 0 }) => V::Got(*import),
                            _ => V::Unk,
                        };
                        set(&mut r, rt, v)
                    }
                    Insn::Ld { size, sext, rt, rn, addr: Addr::Reg { rm: _, ext: _, amt } } if size <= 2 && amt == size => {
                        let v = match get(&r, rn) {
                            V::Const(c) => V::Ent { tab: c, lg: size, signed: sext != 0 },
                            _ => V::Unk,
                        };
                        set(&mut r, rt, v)
                    }
                    Insn::AddSubSh { sf: true, sub: false, set: false, rd, rn, rm, sh: crate::decode::Sh::Lsl, amt } => {
                        let v = match (get(&r, rn), get(&r, rm)) {
                            (V::Const(b), V::Ent { tab, lg, signed }) => V::Tgt { base: b, tab, lg, signed, sh: amt },
                            (V::Ent { tab, lg, signed }, V::Const(b)) if amt == 0 => V::Tgt { base: b, tab, lg, signed, sh: 0 },
                            _ => V::Unk,
                        };
                        set(&mut r, rd, v)
                    }
                    Insn::AddSubExt { sf: true, sub: false, set: false, rd, rn, rm, ext, amt } => {
                        let v = match (get(&r, rn), get(&r, rm), ext) {
                            (V::Const(b), V::Ent { tab, lg, signed }, crate::decode::Ext::Sxtw | crate::decode::Ext::Uxtx | crate::decode::Ext::Sxtx) => {
                                V::Tgt { base: b, tab, lg, signed: signed || ext == crate::decode::Ext::Sxtw, sh: amt }
                            }
                            _ => V::Unk,
                        };
                        set(&mut r, rd, v)
                    }
                    Insn::Br { rn } | Insn::Blr { rn } => {
                        match get(&r, rn) {
                            V::Got(i) => {
                                res.insert(a, Resolved::Import(i));
                            }
                            V::Tgt { base, tab, lg, signed, sh } if matches!(ins, Insn::Br { .. }) => {
                                let ts = self.read_table(m, base, tab, lg, signed, sh, s);
                                if !ts.is_empty() {
                                    tabs.push((tab, tab + ((ts.len() as u64) << lg)));
                                    res.insert(a, Resolved::Table(ts));
                                }
                            }
                            _ => {}
                        }
                        if let Insn::Blr { .. } = ins {
                            for k in 0..19 {
                                r[k] = V::Unk;
                            }
                            r[30] = V::Unk;
                        }
                    }
                    Insn::Bl { .. } => {
                        for k in 0..19 {
                            r[k] = V::Unk;
                        }
                        r[30] = V::Unk;
                    }
                    _ => {
                        // Any other instruction that writes a GPR kills it.
                        let mut defs = vec![];
                        writes(ins, &mut defs);
                        for d in defs {
                            if d != ZR {
                                r[d as usize] = V::Unk;
                            }
                        }
                    }
                }
            }
        }
        self.resolved = res;
        self.data.extend(tabs);
        self.data.sort();
    }

    /// The instructions of [s, e) reachable from `from` without passing w (all of them if an indirect jump is reachable).
    fn reach_avoiding(&self, from: &[u64], s: u64, e: u64, w: u64) -> std::collections::HashSet<u64> {
        let mut seen = std::collections::HashSet::new();
        let mut todo = from.to_vec();
        while let Some(a) = todo.pop() {
            if a == w || a < s || a >= e || !seen.insert(a) {
                continue;
            }
            let Some((_, ins)) = self.insns.get(&a) else { continue };
            match *ins {
                Insn::B { off } => todo.push((a as i64 + off) as u64),
                Insn::Bcond { off, .. } | Insn::Cbz { off, .. } | Insn::Tbz { off, .. } => {
                    todo.push((a as i64 + off) as u64);
                    todo.push(a + 4);
                }
                Insn::Br { .. } => return self.insns.range(s..e).map(|(&a, _)| a).collect(),
                Insn::Ret { .. } | Insn::Eret => {}
                _ => todo.push(a + 4),
            }
        }
        seen
    }

    fn read_table(&self, m: &Macho, base: u64, tab: u64, lg: u8, signed: bool, sh: u8, fstart: u64) -> Vec<u64> {
        let sect = match m.sect_at(tab) {
            Some(s) => s.clone(),
            None => return vec![],
        };
        let mut out = vec![];
        let esz = 1u64 << lg;
        let mut a = tab;
        // A table never spans more than 64k entries; stop at the first entry that does not
        // land on an instruction near this function.
        // A table also ends at the next function start after it.
        let end = self.starts.range(tab + 1..).next().copied().unwrap_or(u64::MAX).min(sect.addr + sect.size);
        while a + esz <= end && out.len() < 65536 {
            let off = match m.off_of(a) {
                Some(o) => o,
                None => break,
            };
            let raw = match lg {
                0 => m.data[off] as u64,
                1 => crate::macho::rd16(&m.data, off) as u64,
                _ => crate::macho::rd32(&m.data, off) as u64,
            };
            let v: i64 = if signed {
                match lg {
                    0 => raw as u8 as i8 as i64,
                    1 => raw as u16 as i16 as i64,
                    _ => raw as u32 as i32 as i64,
                }
            } else {
                raw as i64
            };
            let t = (base as i64).wrapping_add(v << sh) as u64;
            // a target inside the table read so far means we already ran past its end
            if !self.insns.contains_key(&t)
                || (t >= tab && t < a + esz)
                || t < fstart.saturating_sub(0x10_0000)
                || t > fstart + 0x40_0000
            {
                break;
            }
            out.push(t);
            a += esz;
        }
        out.sort();
        out.dedup();
        out
    }
}

/// True if an import of this name may be a Swift async (swifttailcc) function or an async runtime entry point. An
/// async function ends by jumping to one of those, never to anything else.
fn async_import(name: &str) -> bool {
    let n = name.trim_start_matches('_');
    ["swift_task_", "swift_asyncLet_", "swift_continuation_", "swift_taskGroup_", "swift_job_", "swift_distributed"]
        .iter()
        .any(|p| n.starts_with(p))
        || n.to_ascii_lowercase().contains("async")
        // `Ya` is the async function type in Swift manglings; an identifier that happens to contain it only costs
        // the function its classification
        || ((n.starts_with("$s") || n.starts_with("$S")) && n.contains("Ya"))
}

impl Program {
    /// The import a branch to `t` reaches when `t` is a stub (`adrp; ldr; br`).
    pub fn stub_import(&self, t: u64) -> Option<usize> {
        (0..4).map(|k| t + 4 * k).find_map(|a| match (self.insns.get(&a).map(|x| &x.1), self.resolved.get(&a)) {
            (Some(Insn::Br { .. }), Some(Resolved::Import(i))) => Some(*i),
            _ => None,
        })
    }

    /// True if the function at `entry` is certainly not a Swift async function: some way out of it is a `ret` or a
    /// tail call to an import that is not async, and nothing reached marks it async.
    ///
    /// x86 code enters lifted functions through aot_enter, which has to return the way the caller expects. A
    /// swifttailcc (async) callee on x86_64 pops 8 bytes and its caller re-reserves them with `sub rsp, 8` right after
    /// the call, so aot_enter answers a call followed by those bytes with `ret 8`. An ordinary call can be followed
    /// by the same bytes (padding for the next call's stack arguments): SwiftUI's confirmationDialog(..., message:)
    /// calls its message closure that way, the `ret 8` shifted its stack by a word, and it faulted in
    /// swift_getGenericMetadata. Async functions never `ret` (they end by jumping to a continuation, an async callee
    /// or swift_task_switch), so a function that does is answered with a plain `ret`.
    ///
    /// Marks of an async function: the prologue that sets bit 60 of x29 (the extended frame of an async frame), a
    /// tail call to an async import, and x22 (the async context) used as an address before anything is written to
    /// it. An async function can also end in a tail call to a function that does not return (swift_unexpectedError
    /// after a failed `try!`), which is why the last one matters.
    pub fn returns_plainly(&self, imports: &[crate::macho::Import], entry: u64) -> bool {
        use crate::decode::{ExcKind, LogOp};
        // (address, x22 written on the way here)
        let mut todo = vec![(entry, false)];
        let mut seen = BTreeSet::new();
        let mut plain = false;
        while let Some((a, w22)) = todo.pop() {
            if !seen.insert((a, w22)) {
                continue;
            }
            if seen.len() > 4096 {
                return false;
            }
            let Some((_, ins)) = self.insns.get(&a) else { continue };
            let base = match *ins {
                Insn::Ld { rn, .. } | Insn::St { rn, .. } | Insn::Ldp { rn, .. } | Insn::Stp { rn, .. } => Some(rn),
                Insn::VLd { rn, .. } | Insn::VSt { rn, .. } | Insn::VLdp { rn, .. } | Insn::VStp { rn, .. } => Some(rn),
                Insn::Ldex { rn, .. } | Insn::Stex { rn, .. } | Insn::Ldar { rn, .. } | Insn::Atomic { rn, .. } | Insn::Cas { rn, .. } => Some(rn),
                _ => None,
            };
            if base == Some(22) && !w22 {
                return false;
            }
            let mut w = vec![];
            writes(ins, &mut w);
            let w22 = w22 || w.contains(&22);
            // the next instruction, unless it starts another function (after a call that does not return)
            let next = a + 4;
            let fall = |todo: &mut Vec<(u64, bool)>| {
                if !self.starts.contains(&next) {
                    todo.push((next, w22));
                }
            };
            match *ins {
                Insn::LogImm { sf: true, op: LogOp::Orr, rd: 29, rn: 29, imm } if imm == 1 << 60 => return false,
                Insn::Ret { .. } => plain = true,
                Insn::B { off } => {
                    let t = (a as i64 + off) as u64;
                    match self.stub_import(t) {
                        Some(i) if async_import(&imports[i].name) => return false,
                        Some(_) => plain = true,
                        None => todo.push((t, w22)),
                    }
                }
                Insn::Br { .. } => match self.resolved.get(&a) {
                    Some(Resolved::Import(i)) if async_import(&imports[*i].name) => return false,
                    Some(Resolved::Import(_)) => plain = true,
                    Some(Resolved::Table(ts)) => todo.extend(ts.iter().map(|&t| (t, w22))),
                    None => {}
                },
                Insn::Bcond { off, .. } | Insn::Cbz { off, .. } | Insn::Tbz { off, .. } => {
                    todo.push(((a as i64 + off) as u64, w22));
                    fall(&mut todo);
                }
                Insn::Exc { kind: ExcKind::Brk | ExcKind::Hlt | ExcKind::Udf, .. } | Insn::Eret | Insn::Unsup(_) => {}
                _ => fall(&mut todo),
            }
        }
        plain
    }
}

/// General registers an instruction writes (approximate; used only to kill tracked values).
/// The general registers an instruction may change, calls and system calls included (x0..x18 and x30).
fn defs_of(ins: &Insn, out: &mut Vec<u8>) {
    writes(ins, out);
    if matches!(ins, Insn::Bl { .. } | Insn::Blr { .. } | Insn::Exc { .. }) {
        out.extend(0..19u8);
        out.push(30);
    }
    out.retain(|&d| d != ZR);
}

pub fn writes(ins: &Insn, out: &mut Vec<u8>) {
    use Insn::*;
    match *ins {
        Adr { rd, .. } | Adrp { rd, .. } | AddSubImm { rd, .. } | AddSubSh { rd, .. } | AddSubExt { rd, .. } | AddSubC { rd, .. } => out.push(rd),
        LogImm { rd, .. } | LogSh { rd, .. } | MovW { rd, .. } | Bfm { rd, .. } | Extr { rd, .. } | ShV { rd, .. } => out.push(rd),
        Madd { rd, .. } | Mull { rd, .. } | Mulh { rd, .. } | Div { rd, .. } | Csel { rd, .. } | Clz { rd, .. } | Cls { rd, .. } => out.push(rd),
        Rbit { rd, .. } | Rev { rd, .. } | Crc { rd, .. } => out.push(rd),
        Ld { rt, rn, addr, .. } => {
            out.push(rt);
            if let Addr::Imm { mode: Mode::Pre | Mode::Post, .. } = addr {
                out.push(rn)
            }
        }
        St { rn, addr, .. } | VLd { rn, addr, .. } | VSt { rn, addr, .. } => {
            if let Addr::Imm { mode: Mode::Pre | Mode::Post, .. } = addr {
                out.push(rn)
            }
        }
        Ldp { rt, rt2, rn, mode, .. } => {
            out.push(rt);
            out.push(rt2);
            if mode != Mode::Offset {
                out.push(rn)
            }
        }
        Stp { rn, mode, .. } | VLdp { rn, mode, .. } | VStp { rn, mode, .. } => {
            if mode != Mode::Offset {
                out.push(rn)
            }
        }
        LdLane { rn, wb: Some(_), .. } => out.push(rn),
        LdMul { rn, wb: Some(_), .. } | LdRep { rn, wb: Some(_), .. } => out.push(rn),
        Ldex { rt, rt2, .. } => {
            out.push(rt);
            out.push(rt2)
        }
        Stex { rs, .. } => out.push(rs),
        Ldar { rt, .. } | Atomic { rt, .. } => out.push(rt),
        Cas { rs, .. } => out.push(rs),
        Casp { rs, .. } => {
            out.push(rs);
            out.push(rs + 1)
        }
        Mrs { rt, .. } => out.push(rt),
        FmovToG { rd, .. } | Umov { rd, .. } | CvtFI { rd, .. } => out.push(rd),
        Pac { zero: Some(rd) } => out.push(rd),
        Sys { l: true, rt, .. } => out.push(rt),
        Unsup(_) => {
            for k in 0..31 {
                out.push(k)
            }
        }
        _ => {}
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::macho::{Sect, Seg};

    const CODE: u64 = 0x1_0000_0100;
    const GOT_SLOT: u64 = 0x1_0000_4010;
    const ADRP_X8_GOT: u32 = 0x9000_0028; // adrp x8, 0x100004000
    const LDR_X8_SLOT: u32 = 0xf940_0908; // ldr x8, [x8, #0x10]: the bound GOT slot
    const BLR_X8: u32 = 0xd63f_0100;
    const RET: u32 = 0xd65f_03c0;

    fn cbz_x0(words: i64) -> u32 {
        0xb400_0000 | ((words as u32 & 0x7ffff) << 5)
    }
    fn cbnz_x0(words: i64) -> u32 {
        0xb500_0000 | ((words as u32 & 0x7ffff) << 5)
    }
    fn b(words: i64) -> u32 {
        0x1400_0000 | (words as u32 & 0x03ff_ffff)
    }

    /// One function at 0x100000100 (`code`) and a GOT slot at 0x100004010 bound to import 0.
    pub(crate) fn image(code: &[u32]) -> Macho {
        let mut data = vec![0u8; 0x8000];
        for (i, w) in code.iter().enumerate() {
            data[0x100 + 4 * i..0x104 + 4 * i].copy_from_slice(&w.to_le_bytes());
        }
        let seg = |name: &str, vmaddr: u64, fileoff: u64, sects: Vec<Sect>| Seg {
            name: name.into(),
            vmaddr,
            vmsize: 0x4000,
            fileoff,
            filesize: 0x4000,
            maxprot: 5,
            initprot: 5,
            flags: 0,
            sects,
        };
        let text = Sect {
            seg: "__TEXT".into(),
            name: "__text".into(),
            addr: CODE,
            size: 4 * code.len() as u64,
            offset: 0x100,
            align: 2,
            flags: 0x8000_0400,
            reserved1: 0,
            reserved2: 0,
            reserved3: 0,
        };
        let mut fixups = BTreeMap::new();
        fixups.insert(GOT_SLOT, Fixup::Bind { import: 0, addend: 0 });
        Macho {
            data,
            ncmds: 0,
            flags: 0,
            filetype: 2,
            cpusubtype: 0,
            segs: vec![seg("__TEXT", 0x1_0000_0000, 0, vec![text]), seg("__DATA_CONST", 0x1_0000_4000, 0x4000, vec![])],
            cmds: vec![],
            entryoff: Some(0x100),
            func_starts: vec![CODE],
            data_in_code: vec![],
            imports: vec![],
            fixups,
            syms: vec![],
            indirect: vec![],
            undef_names: vec![],
            exports_trie: None,
            encrypted: false,
            base: 0x1_0000_0000,
        }
    }

    /// Indices of the instructions (0 based) whose indirect call/jump resolved to import 0.
    fn resolved(code: &[u32]) -> Vec<usize> {
        let m = image(code);
        let p = Program::build(&m);
        let mut v: Vec<usize> = p
            .resolved
            .iter()
            .filter(|(_, r)| matches!(r, Resolved::Import(0)))
            .map(|(&a, _)| ((a - CODE) / 4) as usize)
            .collect();
        v.sort();
        v
    }

    #[test]
    fn got_call_resolves_in_straight_line_code() {
        assert_eq!(resolved(&[ADRP_X8_GOT, LDR_X8_SLOT, BLR_X8, RET]), vec![2]);
    }

    #[test]
    fn got_call_resolves_across_a_conditional_fallthrough() {
        // the blr is only reached from the load: cbz skips it, nothing else arrives there
        assert_eq!(resolved(&[ADRP_X8_GOT, LDR_X8_SLOT, cbz_x0(2), BLR_X8, RET]), vec![3]);
    }

    #[test]
    fn branch_target_after_an_unconditional_branch_does_not_inherit_the_load() {
        // ionodecache: x8 = *kIOMasterPortDefault's GOT slot on one path, `b end`; the other path (cbz) calls through
        // the x8 its caller passed in. The load must not leak into that block (it called the data import).
        //   0: cbz x0, 4   1: adrp  2: ldr  3: b 5   4: blr x8   5: ret
        let code = [cbz_x0(4), ADRP_X8_GOT, LDR_X8_SLOT, b(2), BLR_X8, RET];
        assert_eq!(resolved(&code), Vec::<usize>::new());
    }

    #[test]
    fn jump_table_base_set_before_a_loop_resolves_inside_it() {
        // Maccy's Sauce (Sequence.first(where:) over key codes): the table base is loaded once before the loop, the
        // `br` is in the loop body, after the loop head (a branch target). It was left unresolved, and at run time its
        // case address "is not a known function start".
        // An early exit jumps over the load, and the epilogue writes x19 again: neither reaches the br.
        //   0: cbz x0, 10  1: adrp x19, table page  2: add x19, x19, #0x100  3: ldrb w9, [x19, x23]  4: adr x8, 7
        //   5: add x8, x8, x9, lsl #2  6: br x8  7: nop  8: nop  9: cbnz x0, 3  10: ldp x20, x19, [sp, #0x40]  11: ret
        const NOP: u32 = 0xd503_201f;
        let code = [
            cbz_x0(10),
            0x9000_0033,
            0x9104_0273,
            0x3877_6a69,
            0x1000_0068,
            0x8b09_0908,
            0xd61f_0100,
            NOP,
            NOP,
            cbnz_x0(-6),
            0xa944_4ff4,
            RET,
        ];
        let mut m = image(&code);
        let table = 0x1_0000_4100u64;
        m.data[0x4100] = 0;
        m.data[0x4101] = 1;
        m.segs[1].sects.push(Sect {
            seg: "__DATA_CONST".into(),
            name: "__const".into(),
            addr: table,
            size: 2,
            offset: 0x4100,
            align: 0,
            flags: 0,
            reserved1: 0,
            reserved2: 0,
            reserved3: 0,
        });
        let p = Program::build(&m);
        match p.resolved.get(&(CODE + 24)) {
            Some(Resolved::Table(t)) => assert_eq!(t, &vec![CODE + 28, CODE + 32]),
            other => panic!("br x8 not resolved to the table: {:?}", other.is_some()),
        }
    }

    #[test]
    fn tlv_descriptor_range() {
        // aot_icall changes only x0 on a call whose x0 is one of these descriptors and whose target is its thunk
        let mut m = image(&[RET]);
        assert_eq!(m.tlv_descriptors(), [0, 0]);
        m.segs[1].sects.push(Sect {
            seg: "__DATA".into(),
            name: "__thread_vars".into(),
            addr: 0x1_0000_4200,
            size: 0x30,
            offset: 0x4200,
            align: 3,
            flags: 0x13,
            reserved1: 0,
            reserved2: 0,
            reserved3: 0,
        });
        assert_eq!(m.tlv_descriptors(), [0x4200, 0x4230]);
    }

    const BR_X8: u32 = 0xd61f_0100;
    const ORR_X29_ASYNC: u32 = 0xb244_03bd; // orr x29, x29, #0x1000000000000000
    const LDR_X0_X22: u32 = 0xf941_a2c0; // ldr x0, [x22, #0x340]
    const MOV_X22_X0: u32 = 0xaa00_03f6;
    const LDR_X1_X22: u32 = 0xf940_02c1; // ldr x1, [x22]
    const STP_X22_X21: u32 = 0xa901_57f6; // stp x22, x21, [sp, #0x10]
    const BR_X0: u32 = 0xd61f_0000;

    /// Program::returns_plainly for one function at CODE whose GOT slot binds `import`.
    fn plain(code: &[u32], import: &str) -> bool {
        let mut m = image(code);
        m.imports = vec![crate::macho::Import { name: import.into(), lib_ordinal: 1, weak: false }];
        let p = Program::build(&m);
        p.returns_plainly(&m.imports, CODE)
    }

    #[test]
    fn a_function_that_returns_returns_plainly() {
        // SwiftUI calls a ViewBuilder closure like this (`sub sp; ...; ret`) from a call followed by `sub rsp, 8`
        assert!(plain(&[STP_X22_X21, MOV_X22_X0, LDR_X1_X22, RET], "_x"));
        // tail call to a Swift function that is not async (Button.init)
        assert!(plain(&[ADRP_X8_GOT, LDR_X8_SLOT, BR_X8], "_$s7SwiftUI6ButtonVA2A4TextVRszrlE_6actionACyAEGAA18LocalizedStringKeyV_yyctcfC"));
    }

    #[test]
    fn async_functions_keep_the_callee_pop() {
        // async frame prologue
        assert!(!plain(&[ORR_X29_ASYNC, RET], "_x"));
        // the async context used before anything is written to x22 (a `try!` failure path ends in swift_unexpectedError)
        assert!(!plain(&[LDR_X0_X22, ADRP_X8_GOT, LDR_X8_SLOT, BR_X8], "_swift_unexpectedError"));
        // tail call to the async runtime or to an async Swift function
        assert!(!plain(&[ADRP_X8_GOT, LDR_X8_SLOT, BR_X8], "_swift_task_switch"));
        assert!(!plain(&[ADRP_X8_GOT, LDR_X8_SLOT, BR_X8], "_$sScTss5NeverORszABRs_rlE5yieldyyYaFZ"));
        // nothing to go by: a jump through a register (a continuation)
        assert!(!plain(&[BR_X0], "_x"));
    }

    #[test]
    fn loop_head_is_a_join() {
        // 0: adrp  1: ldr  2: blr x8 (loop head, also reached from the cbnz below)  3: cbnz x0, 2  4: ret
        let code = [ADRP_X8_GOT, LDR_X8_SLOT, BLR_X8, cbnz_x0(-1), RET];
        assert_eq!(resolved(&code), Vec::<usize>::new());
    }
}
