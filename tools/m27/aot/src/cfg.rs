//! Code discovery: decode every code section, find function starts, group functions that
//! branch into each other's middles into lifting units, and resolve statically known
//! indirect branches (jump tables, calls through GOT slots).

use crate::decode::{decode, Addr, ExcKind, IOp, Insn, Mode, SP, ZR};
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
    /// A Go program (`__go_buildinfo`): Go saves return addresses (gobuf.pc, the morestack caller) and later branches
    /// to them, so every call's return site can be resumed (`resume`, Lifter::go_check, the runtime's aot_go_after).
    pub go: bool,
    /// the program can look at the floating-point exception flags (an import, or `mrs xN, fpsr`): `fcmpe` of a quiet NaN
    /// raises invalid only then
    pub fpflags: bool,
    /// per unit, in Go programs: the return sites of its calls that are in the unit (labels the unit can be entered at)
    pub resume: Vec<Vec<u64>>,
}

/// True for a Go program: its build info section is there.
pub fn is_go(m: &Macho) -> bool {
    m.segs.iter().flat_map(|s| s.sects.iter()).any(|s| s.name == "__go_buildinfo")
}

/// `mrs xN, fpsr`, the floating-point status register, in Insn::Mrs
const FPSR: u16 = 0x5a21;

/// Does the program import a function that tells it the floating-point exception flags?
fn reads_fpflags(m: &Macho) -> bool {
    m.imports.iter().any(|i| matches!(i.name.as_str(), "_fetestexcept" | "_fegetexceptflag" | "_fegetenv" | "_feholdexcept"))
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
        // SQADD, UQADD, SQSUB and UQSUB are lowered without FPSR.QC, the "something saturated" flag. A program that reads
        // FPSR gets them from the interpreter, which sets it as the other saturating instructions do.
        let reads_fpsr = insns.values().any(|x: &(u32, Insn)| matches!(x.1, Insn::Mrs { id: FPSR, .. }));
        if reads_fpsr {
            for x in insns.values_mut() {
                if matches!(x.1, Insn::VInt { op: IOp::Sqadd | IOp::Uqadd | IOp::Sqsub | IOp::Uqsub, .. }) {
                    x.1 = Insn::VInterp { word: x.0 };
                }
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
            go: is_go(m),
            fpflags: reads_fpsr || reads_fpflags(m),
            resume: vec![],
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
        let bases = p.label_bases(m, &starts);
        for (l, _) in &bases {
            starts.remove(l);
        }
        p.starts = starts;
        p.resolve_indirect(m);
        // a label whose function still has a jump to somewhere unknown may be where it goes
        let back: Vec<u64> = bases
            .into_iter()
            .filter(|&(_, (s, e))| {
                p.insns.range(s..e).any(|(&a, (_, i))| matches!(i, Insn::Br { .. }) && !p.resolved.contains_key(&a) && !p.tail_call(a))
            })
            .map(|(l, _)| l)
            .collect();
        if !back.is_empty() {
            p.starts.extend(back);
            p.data.retain(|&(s, e)| m.data_in_code.iter().any(|d| d.0 == s && d.0 + d.1 == e));
            p.resolve_indirect(m);
        }
        // jump tables and data-in-code are read at run time: never treat them as functions
        // (an entry jmp patched there would corrupt the data)
        let data = p.data.clone();
        let before = p.starts.len();
        p.starts.retain(|&a| !data.iter().any(|&(s, e)| a >= s && a < e));
        if p.starts.len() != before {
            eprintln!("m27aot: dropped {} function starts inside code data", before - p.starts.len());
        }
        p.make_units();
        if p.go {
            p.resume_sites();
        }
        p
    }

    /// Go: every call (bl, blr) and its return site become labels the unit can be entered at (the runtime's resume
    /// entry). Go saves return sites (gobuf.pc of morestack, mcall, a goroutine's last call) and also pcs of calls
    /// themselves: every goroutine starts with lr = goexit + 4, the `bl goexit1` after goexit's nop (newproc1), and a
    /// recovered panic goes on at its function's `bl deferreturn`.
    fn resume_sites(&mut self) {
        let mut resume = vec![vec![]; self.units.len()];
        for u in 0..self.units.len() {
            for &a in &self.units[u].addrs {
                if matches!(self.insns[&a].1, Insn::Bl { .. } | Insn::Blr { .. }) {
                    resume[u].push(a);
                    if self.unit_of.get(&(a + 4)) == Some(&u) {
                        resume[u].push(a + 4);
                    }
                }
            }
            resume[u].sort();
            resume[u].dedup();
            self.units[u].labels.extend(resume[u].iter().copied());
        }
        self.resume = resume;
    }

    /// Labels inside a function whose address its own code loads from a constant: the base of a table of label
    /// differences (`goto *(&&x + t[k])`). A pointer into code makes a function start (a table of label addresses needs
    /// them), but one here would cut the function in two, and what its registers hold before the label (the table, the
    /// base) would not be known behind it. With the function's bounds.
    fn label_bases(&self, m: &Macho, starts: &BTreeSet<u64>) -> Vec<(u64, (u64, u64))> {
        let funcs: BTreeSet<u64> = m.func_starts.iter().copied().collect();
        let mut out = BTreeMap::new();
        let mut page = [None::<u64>; 32];
        for (&a, (_, ins)) in &self.insns {
            if funcs.contains(&a) {
                page = [None; 32];
            }
            match *ins {
                Insn::Adrp { rd, imm } if rd < 31 => page[rd as usize] = Some(((a & !0xfff) as i64 + imm) as u64),
                Insn::Ld { size: 3, sext: 0, rn, addr: Addr::Imm { off, mode: Mode::Offset }, .. } if rn < 31 => {
                    let Some(slot) = page[rn as usize].map(|b| (b as i64 + off) as u64) else { continue };
                    if !matches!(m.fixups.get(&slot), Some(Fixup::Rebase { .. })) || !m.sect_at(slot).is_some_and(|s| s.name == "__const") {
                        continue;
                    }
                    let Some(l) = m.ptr_at(slot).filter(|l| starts.contains(l) && !funcs.contains(l)) else { continue };
                    let (Some(&s), Some(&f)) = (funcs.range(..=l).next_back(), funcs.range(..=a).next_back()) else { continue };
                    if s == f {
                        out.insert(l, (s, funcs.range(s + 1..).next().copied().unwrap_or(u64::MAX)));
                    }
                }
                _ => {}
            }
        }
        // pointers to it from anywhere else: a table of label addresses, or data
        let mut refs: HashMap<u64, u32> = HashMap::new();
        for fx in m.fixups.values() {
            if let Fixup::Rebase { target, .. } = fx {
                if out.contains_key(target) {
                    *refs.entry(*target).or_default() += 1;
                }
            }
        }
        out.into_iter().filter(|(l, _)| refs.get(l) == Some(&1)).collect()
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
        let starts: Vec<u64> = self.starts.iter().copied().collect();
        let mut res: HashMap<u64, Resolved> = HashMap::new();
        let mut tabs: Vec<(u64, u64)> = vec![];
        let calls = self.calls();
        // addresses the code forms with `adrp xN; add xN, xN, #k` anywhere in the image: where the optimistic pass takes a
        // table to end at the latest (Chiri's tables lie back to back in __const, one per function, and one with no
        // bound read on into the next gave cases that do not exist)
        let mut formed: BTreeSet<u64> = BTreeSet::new();
        {
            let mut prev: Option<(u64, u8, u64)> = None;
            for (&a, (_, ins)) in &self.insns {
                match *ins {
                    Insn::Adrp { rd, imm } => prev = Some((a, rd, ((a & !0xfff) as i64 + imm) as u64)),
                    Insn::AddSubImm { sf: true, sub: false, set: false, rd, rn, imm } => {
                        if let Some((p, r, page)) = prev {
                            if p + 4 == a && rn == r && rd == r {
                                formed.insert(page.wrapping_add(imm as u64));
                            }
                        }
                        prev = None;
                    }
                    _ => prev = None,
                }
            }
        }
        // branch targets jumped to from another range: where the optimistic pass knows nothing on entry
        let mut external: BTreeSet<u64> = BTreeSet::new();
        for (&a, (_, ins)) in &self.insns {
            if let Insn::B { off } | Insn::Bcond { off, .. } | Insn::Cbz { off, .. } | Insn::Tbz { off, .. } = *ins {
                let t = (a as i64 + off) as u64;
                let rs = self.starts.range(..=a).next_back().copied().unwrap_or(0);
                if t < rs || t >= self.range_end(rs) {
                    external.insert(t);
                }
            }
        }
        let mut joins: BTreeSet<u64> = BTreeSet::new();
        for (&a, (_, ins)) in &self.insns {
            if let Insn::B { off } | Insn::Bcond { off, .. } | Insn::Cbz { off, .. } | Insn::Tbz { off, .. } = *ins {
                joins.insert((a as i64 + off) as u64);
            }
        }
        let mut reads: Vec<(u64, u64)> = vec![];
        for &s in &starts {
            let e = self.range_end(s);
            // Which paths reach a join depends on where the range's jump tables go, and those are what the scan finds.
            // The first scan assumes a table dispatch it has not resolved yet goes nowhere; the scan runs again,
            // following the tables it found, while a `br` some path went through resolves to other cases than that
            // path took. Look: the `br` of one table is reachable from the start without passing the other's base, so
            // with "an indirect branch may go anywhere" neither base stayed known.
            // A table also ends where another table of the range begins (`stops`): Look's two tables lie back to back,
            // and read on into the second, the first got a case at every instruction of the second's loop, a path to
            // it that skips its base. Tables are only added to `known` and stops only grow (tables only get shorter),
            // so this ends.
            // A base can also be written again with the same value on the way back to the loop head (switchhosts: x20
            // is reused in the cases and set to the table again by adrp/add before the loop goes round): a write that
            // gave the same value in the previous scan (`same`) counts as D does. The scan runs again when one did not
            // give that value after all, or when a register was lost at a join while another write gave its value.
            let mut known: HashMap<u64, Vec<u64>> = HashMap::new();
            let mut stops: BTreeSet<u64> = BTreeSet::new();
            let mut same: DefVals = HashMap::new();
            let mut now = vec![]; // what the scan's loads read from the code
            for round in 0.. {
                let mut passed = std::collections::HashSet::new();
                let (r, t, vals, retry) = self.scan_range(m, s, e, &joins, &known, &stops, &mut passed, &same, &calls, &mut now);
                same = vals;
                let n = stops.len();
                stops.extend(t.iter().map(|&(tab, _)| tab));
                // a table read past a stop found after it
                let mut again = retry || (stops.len() != n && t.iter().any(|&(tab, end)| stops.range(tab + 1..end).next().is_some()));
                for (&a, v) in &r {
                    if let Resolved::Table(ts) = v {
                        if known.get(&a) != Some(ts) {
                            again |= passed.contains(&a);
                            known.insert(a, ts.clone());
                        }
                    }
                }
                // a dispatch still unresolved: once more with this scan's values, which joins may recover
                if round == 0 && !again && self.insns.range(s..e).any(|(&a, _)| self.table_dispatch(a) && !r.contains_key(&a)) {
                    again = true;
                }
                if !again || round == 8 {
                    // dispatches still unresolved: the optimistic pass (table bases kept in other registers and
                    // copied back, which the walk above never sees as one value)
                    let mut r = r;
                    let mut t = t;
                    if self.insns.range(s..e).any(|(&a, _)| self.table_dispatch(a) && !r.contains_key(&a)) {
                        let mut tables: HashMap<u64, Vec<u64>> = r.iter().filter_map(|(&a, v)| if let Resolved::Table(ts) = v { Some((a, ts.clone())) } else { None }).collect();
                        let stops2: BTreeSet<u64> = stops.iter().copied().chain(t.iter().map(|&(tab, _)| tab)).collect();
                        for (a, ts, tab, end) in self.optimistic_tables(m, s, e, &mut tables, &stops2, &calls, &external, &formed) {
                            r.insert(a, Resolved::Table(ts));
                            t.push((tab, end));
                        }
                    }
                    res.extend(r);
                    tabs.extend(t);
                    reads.append(&mut now);
                    break;
                }
            }
        }
        self.resolved = res;
        self.data.extend(tabs);
        self.constants_in_code(m, reads, joins);
        self.data.sort();
    }

    /// Constants between functions that hand-written assembly loads by address (`adr x2, coeffs; ld1 {v0.4s-v3.4s}, [x2]`),
    /// without a data-in-code entry. Their label is in LC_FUNCTION_STARTS like any other, and the jump written over a
    /// function's entry (link.rs) turned the first coefficient of tract's sigmoid and tanh into the jump's distance:
    /// wrong or not by where the stub lay. `reads`: what loads read, address and length; `jumps`: branch targets.
    fn constants_in_code(&mut self, m: &Macho, reads: Vec<(u64, u64)>, jumps: BTreeSet<u64>) {
        // (jump tables are data already)
        let known = |t: u64| self.data.iter().any(|&(s, e)| t >= s && t < e);
        let reads: BTreeSet<(u64, u64)> = reads.into_iter().filter(|r| r.0 % 4 == 0 && self.insns.contains_key(&r.0) && !known(r.0)).collect();
        if reads.is_empty() {
            return;
        }
        let mut code = jumps;
        code.extend(self.eh.pads.iter().copied());
        code.extend(self.insns.iter().filter_map(|(&a, (_, i))| if let Insn::Bl { off } = i { Some((a as i64 + off) as u64) } else { None }));
        code.extend(m.fixups.iter().filter_map(|(_, f)| if let Fixup::Rebase { target, .. } = f { Some(*target) } else { None }));
        code.extend(self.resolved.values().flat_map(|r| if let Resolved::Table(ts) = r { ts.clone() } else { vec![] }));
        let mut found = vec![];
        for (t, len) in reads {
            // nothing gets there as code: no jump, call or pointer, and what comes before does not run on into it
            let before = self.insns.range(..t).rev().map(|(&a, (w, i))| (a, *w, i)).find(|&(_, w, _)| w != 0xd503_201f && w != 0);
            let ends = before.map_or(true, |(_, _, i)| matches!(i, Insn::B { .. } | Insn::Br { .. } | Insn::Ret { .. }));
            if code.contains(&t) || !ends {
                continue;
            }
            let next = |s: &BTreeSet<u64>| s.range(t + 1..).next().copied().unwrap_or(u64::MAX);
            let sect = self.code.iter().find(|c| t >= c.0 && t < c.1).map_or(t, |c| c.1);
            let end = next(&self.starts).min(next(&code)).max(t + len).min(sect);
            found.push((t, end));
        }
        for &(t, end) in &found {
            let gone: Vec<u64> = self.insns.range(t..end).map(|(&a, _)| a).collect();
            gone.iter().for_each(|a| drop(self.insns.remove(a)));
        }
        if !found.is_empty() {
            let n = found.iter().filter(|f| self.starts.contains(&f.0)).count();
            eprintln!("m27aot: constants in the code read by loads: {} places, {n} of them listed as functions, first {:x}", found.len(), found[0].0);
        }
        self.data.extend(found);
    }

    /// One scan of [s, e) for resolve_indirect. `known`: jump tables of the range (br address -> targets) whose cases
    /// the paths into a join follow; `stops`: where tables of the range begin (no table reads past one). `passed` gets
    /// the `br`s a path into a join went through. `same`: the values the writes left in the previous scan. Returns
    /// the resolved branches, the tables, the values the writes left in this scan, and whether to scan again.
    fn scan_range(
        &self,
        m: &Macho,
        s: u64,
        e: u64,
        joins: &BTreeSet<u64>,
        known: &HashMap<u64, Vec<u64>>,
        stops: &BTreeSet<u64>,
        passed: &mut std::collections::HashSet<u64>,
        same: &DefVals,
        calls: &Calls,
        reads: &mut Vec<(u64, u64)>,
    ) -> (HashMap<u64, Resolved>, Vec<(u64, u64)>, DefVals, bool) {
        reads.clear();
        let mut res: HashMap<u64, Resolved> = HashMap::new();
        let mut tabs: Vec<(u64, u64)> = vec![];
        // At a join a register keeps its value if the write that gave it (D) reaches the join on every path: no path
        // from the start or from another write of the register gets there without passing D. A table base loaded
        // before a loop and used in it (Maccy's Sauce: `adrp/add x19, table` before the loop, `ldrb w9, [x19, x23];
        // adr; add; br` inside) stays known; registers the epilogue restores are written again later, so "last
        // write in the function" is not enough.
        let mut wrote: [Vec<u64>; 33] = std::array::from_fn(|_| vec![]);
        let mut defs = vec![];
        for (&a, (_, ins)) in self.insns.range(s..e) {
            defs.clear();
            defs_of(a, ins, calls, &mut defs);
            for &d in &defs {
                wrote[d as usize].push(a);
            }
        }
        let mut lastdef: [Option<u64>; 33] = [None; 33];
        let mut bad: HashMap<(usize, u64), std::collections::HashSet<u64>> = HashMap::new();
        // the table bases of the range's dispatches (`ldrb/ldrh/ldrsw ..., [base, index]` just before a `br`): the only
        // registers a join tries to recover (trying every register at every join tripled the scan's time)
        let mut want = 0u64;
        if !same.is_empty() {
            for (&a, _) in self.insns.range(s..e) {
                if let Some(rn) = self.dispatch_base(a) {
                    want |= 1 << rn;
                }
            }
        }
        let mut vals: DefVals = HashMap::new();
        // writes taken to give a value (write, register, value), and registers lost at a join (register, D, value)
        let mut assumed: Vec<(u64, u8, V)> = vec![];
        let mut lost: Vec<(usize, u64, V)> = vec![];
        let mut r = [V::Unk; 33];
        let get = |r: &[V; 33], n: u8| if n == ZR { V::Const(0) } else { r[n as usize] };
        let mut prev: Option<(u64, bool)> = None; // previous instruction: address, falls through
        for (&a, (_, ins)) in self.insns.range(s..e) {
            if joins.contains(&a) || prev.map_or(false, |(p, falls)| !falls || p + 4 != a) {
                for k in 0..33 {
                    let v = r[k];
                    let keep = v != V::Unk
                        && lastdef[k].map_or(false, |d| {
                            let set = bad.entry((k, d)).or_insert_with(|| {
                                let mut avoid = vec![d];
                                for &w in &wrote[k] {
                                    if w != d && same.get(&(w, k as u8)) == Some(&v) {
                                        avoid.push(w);
                                        assumed.push((w, k as u8, v));
                                    }
                                }
                                let mut seeds = vec![s];
                                seeds.extend(wrote[k].iter().filter(|w| !avoid.contains(w)).map(|&w| w + 4));
                                self.reach_avoiding(&seeds, s, e, &avoid, known, passed, calls)
                            });
                            let ok = !set.contains(&a);
                            if !ok {
                                lost.push((k, d, v));
                            }
                            ok
                        });
                    if !keep {
                        r[k] = V::Unk;
                        if want >> k & 1 == 0 {
                            continue;
                        }
                        // The path into the join this walk came along lost it, but every path may still bring one
                        // constant: neohtop sets a table base, jumps to the loop's dispatch, and the code in between
                        // in address order (the walk's path) starts from somewhere else. A write that gave a constant
                        // in the previous scan, and the writes that gave the same, reach the join on every path: take it.
                        let mut cands: Vec<(u64, u64)> = wrote[k]
                            .iter()
                            .filter_map(|&w| match same.get(&(w, k as u8)) {
                                Some(&V::Const(c)) => Some((c, w)),
                                _ => None,
                            })
                            .collect();
                        cands.sort();
                        cands.dedup_by_key(|x| x.0);
                        for (c, w0) in cands {
                            let set = bad.entry((k, w0 | 1 << 63)).or_insert_with(|| {
                                let avoid: Vec<u64> = wrote[k].iter().copied().filter(|&w| same.get(&(w, k as u8)) == Some(&V::Const(c))).collect();
                                let mut seeds = vec![s];
                                seeds.extend(wrote[k].iter().filter(|w| !avoid.contains(w)).map(|&w| w + 4));
                                self.reach_avoiding(&seeds, s, e, &avoid, known, passed, calls)
                            });
                            // and that value gets there at all (not a place no path reaches, case 0 of the
                            // dispatch itself, or what a later write to the same register changes)
                            let flows = (!set.contains(&a))
                                && bad
                                    .entry((k, w0 | 1 << 62))
                                    .or_insert_with(|| {
                                        let (giving, others): (Vec<u64>, Vec<u64>) = wrote[k].iter().partition(|&&w| same.get(&(w, k as u8)) == Some(&V::Const(c)));
                                        let from: Vec<u64> = giving.iter().map(|&w| w + 4).collect();
                                        self.reach_avoiding(&from, s, e, &others, known, passed, calls)
                                    })
                                    .contains(&a);
                            if flows {
                                for &w in &wrote[k] {
                                    if same.get(&(w, k as u8)) == Some(&V::Const(c)) {
                                        assumed.push((w, k as u8, V::Const(c)));
                                    }
                                }
                                r[k] = V::Const(c);
                                break;
                            }
                        }
                    }
                }
            }
            prev = Some((a, !matches!(ins, Insn::B { .. } | Insn::Br { .. } | Insn::Ret { .. } | Insn::Eret) && !calls.noret.contains(&a)));
            defs.clear();
            defs_of(a, ins, calls, &mut defs);
            for &d in &defs {
                lastdef[d as usize] = Some(a);
            }
            match *ins {
                Insn::Br { rn } | Insn::Blr { rn } => {
                    match get(&r, rn) {
                        V::Got(i) => {
                            res.insert(a, Resolved::Import(i));
                        }
                        V::Tgt { base, tab, lg, signed, sh } if matches!(ins, Insn::Br { .. }) => {
                            let stop = stops.range(tab + 1..).next().copied().unwrap_or(u64::MAX);
                            let ts = self.read_table(m, base, tab, lg, signed, sh, s, stop);
                            if !ts.is_empty() {
                                tabs.push((tab, tab + ((ts.len() as u64) << lg)));
                                res.insert(a, Resolved::Table(ts));
                            }
                        }
                        V::Row { base } if matches!(ins, Insn::Br { .. }) => {
                            let ts = self.branch_row(base);
                            if ts.len() > 1 {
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
                _ => {
                    if let Some((rn, off, len)) = loads(ins) {
                        match (rn, get(&r, rn.unwrap_or(ZR))) {
                            (None, _) => reads.push(((a as i64 + off) as u64, len)),
                            (Some(_), V::Const(b)) => reads.push(((b as i64 + off) as u64, len)),
                            _ => {}
                        }
                    }
                    self.transfer(m, a, ins, &mut r, calls)
                }
            }
            for &d in &defs {
                if r[d as usize] != V::Unk {
                    vals.insert((a, d), r[d as usize]);
                }
            }
        }
        // again if a write taken to give a value gave another, or if a lost register's value is one another write gave
        // (and that write was not taken into account yet)
        let retry = assumed.iter().any(|&(w, k, v)| vals.get(&(w, k)) != Some(&v))
            || lost.iter().any(|&(k, d, v)| {
                wrote[k].iter().any(|&w| w != d && vals.get(&(w, k as u8)) == Some(&v) && same.get(&(w, k as u8)) != Some(&v))
            });
        (res, tabs, vals, retry)
    }

    /// Tables the scan above left unresolved in [s, e), found by optimistic constant propagation over the range's
    /// branches: every instruction starts unknown-yet (not visited), values meet at joins (equal or unknown), and the
    /// loop runs to a fixpoint, so a value that goes round a loop through copies stays known if nothing else reaches.
    /// Chiri keeps a table base in x27 and parks it in x21 inside the loop (`mov x21, x27 ... mov x27, x21`), KeyEcho
    /// in x17 and x28: the walk above loses those at the loop head. Entries (the start, jumps from other ranges,
    /// landing pads) start with nothing known; a call that never returns has no successor, other calls clobber what
    /// `calls` says. A dispatch whose index is bounded (`and #mask`, `ubfx`, a byte or halfword load, or `cmp #n` with
    /// `b.hi` before it) reads no more entries than that. Returns (br, cases, table start, table end).
    #[allow(clippy::too_many_arguments)]
    fn optimistic_tables(
        &self,
        m: &Macho,
        s: u64,
        e: u64,
        tables: &mut HashMap<u64, Vec<u64>>,
        stops: &BTreeSet<u64>,
        calls: &Calls,
        external: &BTreeSet<u64>,
        formed: &BTreeSet<u64>,
    ) -> Vec<(u64, Vec<u64>, u64, u64)> {
        // entries: the start, branch targets from outside the range, landing pads
        let mut entries: BTreeSet<u64> = external.range(s..e).copied().collect();
        entries.insert(s);
        for &p in self.eh.pads.range(s..e) {
            entries.insert(p);
        }
        let dispatches: Vec<(u64, u8)> = self
            .insns
            .range(s..e)
            .filter_map(|(&a, (_, ins))| match *ins {
                Insn::Br { rn } if self.table_dispatch(a) => Some((a, rn)),
                _ => None,
            })
            .collect();
        // the base registers of the dispatches' register-indexed loads
        let base_regs: BTreeSet<u8> = dispatches
            .iter()
            .filter_map(|&(a, _)| self.dispatch_base(a).filter(|&rn| rn != SP && rn != ZR))
            .collect();
        // The cases each dispatch is taken to have while propagating: none at first; then, for every dispatch whose
        // target the propagation knows, its table read ending at any other table base the range loads and at the
        // index's bound (a table the scan above read on into the next one gave cases inside other code: paths that do
        // not exist, along which every value is lost), and for the others what the scan above found. Rounds go on until
        // the tables read are the ones the edges came from.
        let mut edges: HashMap<u64, Vec<u64>> = HashMap::new();
        let mut last: Option<HashMap<u64, (u64, Vec<u64>, u64)>> = None;
        for _ in 0..8 {
            let mut st: HashMap<u64, [V; 33]> = HashMap::new();
            let mut work: Vec<u64> = vec![];
            for &x in &entries {
                st.insert(x, [V::Unk; 33]);
                work.push(x);
            }
            let succ = |a: u64, ins: &Insn| -> Vec<u64> {
                let mut v = vec![];
                match *ins {
                    Insn::B { off } => v.push((a as i64 + off) as u64),
                    Insn::Bcond { off, .. } | Insn::Cbz { off, .. } | Insn::Tbz { off, .. } => {
                        v.push((a as i64 + off) as u64);
                        v.push(a + 4);
                    }
                    Insn::Br { .. } => v.extend(edges.get(&a).cloned().unwrap_or_default()),
                    Insn::Ret { .. } | Insn::Eret => {}
                    Insn::Exc { kind: crate::decode::ExcKind::Udf | crate::decode::ExcKind::Brk, .. } => {}
                    Insn::Bl { .. } if calls.noret.contains(&a) => {}
                    _ => v.push(a + 4),
                }
                v.retain(|&t| t >= s && t < e && self.insns.contains_key(&t));
                v
            };
            let mut steps = 0usize;
            while let Some(a) = work.pop() {
                steps += 1;
                if steps > 50 * (e - s) as usize + 10_000 {
                    return vec![]; // no fixpoint in sight: give up on this range
                }
                let Some((_, ins)) = self.insns.get(&a) else { continue };
                let mut r = st[&a];
                match *ins {
                    Insn::Br { .. } => {}
                    Insn::Blr { .. } => {
                        for k in 0..19 {
                            r[k] = V::Unk;
                        }
                        r[30] = V::Unk;
                    }
                    _ => self.transfer(m, a, ins, &mut r, calls),
                }
                for t in succ(a, ins) {
                    match st.get_mut(&t) {
                        None => {
                            st.insert(t, r);
                            work.push(t);
                        }
                        Some(old) => {
                            let mut changed = false;
                            for k in 0..33 {
                                if old[k] != r[k] && old[k] != V::Unk {
                                    old[k] = V::Unk;
                                    changed = true;
                                }
                            }
                            if changed {
                                work.push(t);
                            }
                        }
                    }
                }
            }
            // where tables begin: every constant a dispatch's base register holds anywhere in the range (Chiri's second
            // base is set before its dispatch is reached at all), and the bases of the targets the propagation knows
            let mut bases: BTreeSet<u64> = stops.clone();
            for r in st.values() {
                for &k in &base_regs {
                    if let V::Const(c) = r[k as usize] {
                        bases.insert(c);
                    }
                }
            }
            for &(a, rn) in &dispatches {
                if let Some(V::Tgt { tab, .. }) = st.get(&a).map(|r| if rn == ZR { V::Unk } else { r[rn as usize] }) {
                    bases.insert(tab);
                }
            }
            let mut now: HashMap<u64, (u64, Vec<u64>, u64)> = HashMap::new();
            for &(a, rn) in &dispatches {
                let Some(V::Tgt { base, tab, lg, signed, sh }) = st.get(&a).map(|r| if rn == ZR { V::Unk } else { r[rn as usize] }) else { continue };
                let mut stop = bases.range(tab + 1..).next().copied().unwrap_or(u64::MAX);
                stop = stop.min(formed.range(tab + 1..).next().copied().unwrap_or(u64::MAX));
                if let Some(n) = self.index_bound(a) {
                    stop = stop.min(tab + (n << lg));
                }
                let ts = self.read_table(m, base, tab, lg, signed, sh, s, stop);
                if !ts.is_empty() {
                    now.insert(a, (tab, ts.clone(), tab + ((ts.len() as u64) << lg)));
                }
            }
            if last.as_ref() == Some(&now) {
                // a fixpoint: the cases it found hold with every edge they make. Report the dispatches the scan
                // above left unresolved.
                let mut out = vec![];
                for (a, (tab, ts, end)) in now {
                    if !tables.contains_key(&a) {
                        tables.insert(a, ts.clone());
                        out.push((a, ts, tab, end));
                    }
                }
                out.sort();
                return out;
            }
            // the next round: these cases, and what the scan above found where the propagation knows nothing
            edges = tables.iter().filter(|(a, _)| !now.contains_key(a)).map(|(a, t)| (*a, t.clone())).collect();
            for (a, (_, ts, _)) in &now {
                edges.insert(*a, ts.clone());
            }
            last = Some(now);
        }
        vec![]
    }

    /// The number of entries the index of the table dispatch `br` at `a` can select, when the code bounds it just before:
    /// `and wI, wX, #(2^k - 1)`, `ubfx`/`uxtb`/`uxth`, a byte or halfword load, or `cmp wI, #n` with a `b.hi` (n + 1) or
    /// `b.hs` (n) shortly before the dispatch.
    fn index_bound(&self, a: u64) -> Option<u64> {
        let back: Vec<(u64, &Insn)> = self.insns.range(a.saturating_sub(64)..a).rev().map(|(&x, (_, i))| (x, i)).collect();
        let idx = back.iter().find_map(|(_, i)| match **i {
            Insn::Ld { addr: Addr::Reg { rm, .. }, .. } => Some(rm),
            _ => None,
        })?;
        for &(x, i) in &back {
            match *i {
                Insn::LogImm { op: crate::decode::LogOp::And, rd, imm, .. } if rd == idx && imm != 0 && (imm & (imm + 1)) == 0 => return Some(imm + 1),
                Insn::Bfm { op: 2, rd, immr: 0, imms, .. } if rd == idx => return Some(1u64 << (imms as u64 + 1).min(32)),
                Insn::Ld { size, rt, .. } if rt == idx && size <= 1 => return Some(1u64 << (8 << size)),
                Insn::Bcond { cond, .. } if cond == 8 || cond == 2 => {
                    // b.hi / b.hs: the compare before it
                    if let Some((_, Insn::AddSubImm { sub: true, set: true, rd: ZR, rn, imm, .. })) = self.insns.get(&(x - 4)).map(|(w, i)| (w, i)) {
                        if *rn == idx {
                            return Some(if cond == 8 { *imm as u64 + 1 } else { *imm as u64 });
                        }
                    }
                }
                _ => {}
            }
            let mut d = vec![];
            writes(i, &mut d);
            if d.contains(&idx) {
                return None;
            }
        }
        None
    }

    /// One instruction's effect on the scan's register values (all but `br`/`blr`, which resolve).
    fn transfer(&self, m: &Macho, a: u64, ins: &Insn, r: &mut [V; 33], calls: &Calls) {
        let get = |r: &[V; 33], n: u8| if n == ZR { V::Const(0) } else { r[n as usize] };
        let set = |r: &mut [V; 33], n: u8, v: V| {
            if n != ZR {
                r[n as usize] = v
            }
        };
        match *ins {
            Insn::Adrp { rd, imm } => set(r, rd, V::Const(((a & !0xfff) as i64 + imm) as u64)),
            Insn::Adr { rd, imm } => set(r, rd, V::Const((a as i64 + imm) as u64)),
            Insn::AddSubImm { sf: true, sub: false, set: false, rd, rn, imm } => {
                let v = match get(r, rn) {
                    V::Const(c) => V::Const(c.wrapping_add(imm as u64)),
                    _ => V::Unk,
                };
                set(r, rd, v)
            }
            Insn::LogSh { sf: true, op: crate::decode::LogOp::Orr, inv: false, rd, rn: ZR, rm, amt: 0, .. } => {
                let v = get(r, rm);
                set(r, rd, v)
            }
            Insn::Ld { size: 3, sext: 0, rt, rn, addr: Addr::Imm { off, mode: Mode::Offset } } if rn != SP => {
                let v = match get(r, rn) {
                    V::Const(c) => {
                        let slot = (c as i64 + off) as u64;
                        match m.fixups.get(&slot) {
                            Some(Fixup::Bind { import, addend: 0 }) if !m.writable(slot) => V::Got(*import),
                            // the address of a label out of the constant pool: `goto *(&&x + t[k])` (interpreters,
                            // with a table of label differences) has it for the base its entries are added to
                            Some(Fixup::Rebase { .. }) if m.sect_at(slot).is_some_and(|s| s.name == "__const") => match m.ptr_at(slot) {
                                Some(t) if self.insns.contains_key(&t) => V::Const(t),
                                _ => V::Unk,
                            },
                            _ => V::Unk,
                        }
                    }
                    _ => V::Unk,
                };
                set(r, rt, v)
            }
            // `nop; ldr x16, slot; br x16`: what the linker makes of adrp + ldr when the slot is near
            Insn::Ld { size: 3, sext: 0, rt, addr: Addr::Lit { off }, .. } => {
                let slot = (a as i64 + off) as u64;
                let v = match m.fixups.get(&slot) {
                    Some(Fixup::Bind { import, addend: 0 }) if !m.writable(slot) => V::Got(*import),
                    _ => V::Unk,
                };
                set(r, rt, v)
            }
            Insn::Ld { size, sext, rt, rn, addr: Addr::Reg { rm: _, ext: _, amt } } if size <= 2 && amt == size => {
                let v = match get(r, rn) {
                    V::Const(c) => V::Ent { tab: c, lg: size, signed: sext != 0 },
                    _ => V::Unk,
                };
                set(r, rt, v)
            }
            Insn::AddSubSh { sf: true, sub: false, set: false, rd, rn, rm, sh: crate::decode::Sh::Lsl, amt } => {
                let v = match (get(r, rn), get(r, rm)) {
                    (V::Const(b), V::Ent { tab, lg, signed }) => V::Tgt { base: b, tab, lg, signed, sh: amt },
                    (V::Ent { tab, lg, signed }, V::Const(b)) if amt == 0 => V::Tgt { base: b, tab, lg, signed, sh: 0 },
                    (V::Const(base), V::Unk) if amt == 2 => V::Row { base },
                    _ => V::Unk,
                };
                set(r, rd, v)
            }
            Insn::AddSubExt { sf: true, sub: false, set: false, rd, rn, rm, ext, amt } => {
                let v = match (get(r, rn), get(r, rm), ext) {
                    (V::Const(b), V::Ent { tab, lg, signed }, crate::decode::Ext::Sxtw | crate::decode::Ext::Uxtx | crate::decode::Ext::Sxtx) => {
                        V::Tgt { base: b, tab, lg, signed: signed || ext == crate::decode::Ext::Sxtw, sh: amt }
                    }
                    _ => V::Unk,
                };
                set(r, rd, v)
            }
            Insn::Bl { off } if calls.helpers.contains(&a) => {
                // its instructions run in the caller's registers, copies too: with -Oz `mov x16, x26`, which puts a parked
                // table base back, is in an outlined function
                let mut x = (a as i64 + off) as u64;
                while let Some((_, i)) = self.insns.get(&x).filter(|(_, i)| !matches!(i, Insn::Ret { .. })) {
                    self.transfer(m, x, i, r, calls);
                    x += 4;
                }
                r[30] = V::Unk;
            }
            Insn::Bl { .. } => match calls.clobbers.get(&a) {
                Some(&mask) => {
                    for k in 0..31 {
                        if mask >> k & 1 != 0 {
                            r[k] = V::Unk;
                        }
                    }
                    r[30] = V::Unk;
                }
                None => {
                    for k in 0..19 {
                        r[k] = V::Unk;
                    }
                    r[30] = V::Unk;
                }
            },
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

    /// The instructions of [s, e) reachable from `from` without passing one of `avoid`. A jump table in `known` goes to its cases; a
    /// table dispatch not resolved (yet) is taken to go nowhere: if it stays unresolved, running it stops the program
    /// anyway ("not a known function start"). Any other indirect jump may go anywhere (all of them are returned).
    fn reach_avoiding(
        &self,
        from: &[u64],
        s: u64,
        e: u64,
        avoid: &[u64],
        known: &HashMap<u64, Vec<u64>>,
        passed: &mut std::collections::HashSet<u64>,
        calls: &Calls,
    ) -> std::collections::HashSet<u64> {
        let mut seen = std::collections::HashSet::new();
        let mut todo = from.to_vec();
        while let Some(a) = todo.pop() {
            if avoid.contains(&a) || a < s || a >= e || !seen.insert(a) {
                continue;
            }
            let Some((_, ins)) = self.insns.get(&a) else { continue };
            match *ins {
                Insn::B { off } => todo.push((a as i64 + off) as u64),
                Insn::Bcond { off, .. } | Insn::Cbz { off, .. } | Insn::Tbz { off, .. } => {
                    todo.push((a as i64 + off) as u64);
                    todo.push(a + 4);
                }
                Insn::Br { .. } => {
                    passed.insert(a);
                    match known.get(&a) {
                        Some(ts) => todo.extend(ts),
                        None if self.table_dispatch(a) || self.tail_call(a) => {}
                        None => return self.insns.range(s..e).map(|(&a, _)| a).collect(),
                    }
                }
                Insn::Ret { .. } | Insn::Eret => {}
                Insn::Bl { .. } if calls.noret.contains(&a) => {}
                _ => todo.push(a + 4),
            }
        }
        seen
    }

    /// True if the `br` at `a` leaves the function: a tail call, after the epilogue put the caller's return address back
    /// in x30 (`ldp x29, x30, [sp], #16; br x6`, glide's toml on_scalar calling its callback). A computed goto inside the
    /// function does not restore x30 first. Only the straight-line code just before the `br` is looked at.
    fn tail_call(&self, a: u64) -> bool {
        for (_, (_, i)) in self.insns.range(a.saturating_sub(32)..a).rev() {
            match *i {
                Insn::Ldp { rt, rt2, rn: SP, .. } if rt == 30 || rt2 == 30 => return true,
                Insn::Ld { rt: 30, rn: SP, .. } => return true,
                Insn::B { .. } | Insn::Br { .. } | Insn::Ret { .. } | Insn::Eret | Insn::Bl { .. } | Insn::Blr { .. } => return false,
                Insn::Bcond { .. } | Insn::Cbz { .. } | Insn::Tbz { .. } => return false,
                _ => {
                    let mut w = vec![];
                    writes(i, &mut w);
                    if w.contains(&30) {
                        return false;
                    }
                }
            }
        }
        false
    }

    /// The `br`s that dispatch through a jump table whose cases were not found: running one stops the program ("not a known
    /// function start").
    pub fn unresolved_tables(&self) -> Vec<u64> {
        let mut v: Vec<u64> = self.insns.iter().filter(|(a, (_, i))| matches!(i, Insn::Br { .. }) && !self.resolved.contains_key(a) && self.table_dispatch(**a)).map(|(&a, _)| a).collect();
        v.sort();
        v
    }

    /// True if the `br` at `a` dispatches through a jump table.
    fn table_dispatch(&self, a: u64) -> bool {
        self.dispatch_base(a).is_some()
    }

    /// The register with the table's address, if the `br` at `a` dispatches through a jump table: the target is a sum, and
    /// one side of it a register-indexed load of a byte, halfword or word entry (`ldrb`/`ldrh`/`ldrsw ..., [base, index,
    /// lsl #n]`). Follows the registers back from the `br`: the compiler puts instructions of the cases in between, and
    /// with -Oz calls of outlined ones.
    fn dispatch_base(&self, a: u64) -> Option<u8> {
        let Some((_, Insn::Br { rn })) = self.insns.get(&a) else { return None };
        let mut want = vec![*rn];
        let mut summed = false;
        for (_, (_, i)) in self.insns.range(a.saturating_sub(64)..a).rev() {
            match *i {
                Insn::B { .. } | Insn::Br { .. } | Insn::Blr { .. } | Insn::Ret { .. } | Insn::Eret => return None,
                Insn::Ld { size, rt, rn, addr: Addr::Reg { .. }, .. } if summed && size <= 2 && want.contains(&rt) => return Some(rn),
                Insn::AddSubSh { sub: false, set: false, rd, rn, rm, .. } | Insn::AddSubExt { sub: false, set: false, rd, rn, rm, .. } if !summed && want == [rd] => {
                    want = vec![rn, rm];
                    summed = true;
                    continue;
                }
                _ => {}
            }
            let mut w = vec![];
            writes(i, &mut w);
            want.retain(|r| !w.contains(r));
            if want.is_empty() {
                return None;
            }
        }
        None
    }

    /// The cases of a `br` into a row of `b` instructions, as hand-written assembly has them (tract's kernels, in every
    /// Rust program that runs a network with it: `adr x3, row; add x3, x3, x2, lsl #2; br x3`). There is no table to
    /// read: the row is code, and ends at the first instruction that is not a `b`.
    fn branch_row(&self, base: u64) -> Vec<u64> {
        (0..1024).map(|i| base + 4 * i).take_while(|a| matches!(self.insns.get(a), Some((_, Insn::B { .. })))).collect()
    }

    #[allow(clippy::too_many_arguments)]
    fn read_table(&self, m: &Macho, base: u64, tab: u64, lg: u8, signed: bool, sh: u8, fstart: u64, stop: u64) -> Vec<u64> {
        let sect = match m.sect_at(tab) {
            Some(s) => s.clone(),
            None => return vec![],
        };
        let mut out = vec![];
        let esz = 1u64 << lg;
        let fend = self.range_end(fstart);
        let mut a = tab;
        // A table never spans more than 64k entries; stop at the first entry that does not
        // land on an instruction near this function.
        // A table also ends at the next function start after it.
        let end = self.starts.range(tab + 1..).next().copied().unwrap_or(u64::MAX).min(sect.addr + sect.size).min(stop);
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
                // the cases are in the function: reading on past the table's end otherwise found "targets" in the next
                // functions, which joined thousands of them into one unit (KeyEcho: 702k instructions in one, 12 GB)
                || t < fstart
                || t >= fend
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
        // Only what a stub is made of on the way: the last function of __text can be a `ret` or a `b` right before the
        // first stub, and was taken for it (its callers' x8 then made another import a struct-return one).
        for a in (0..4).map(|k| t + 4 * k) {
            match (self.insns.get(&a).map(|x| &x.1), self.resolved.get(&a)) {
                (Some(Insn::Br { .. }), Some(Resolved::Import(i))) => return Some(*i),
                (Some(Insn::Adrp { .. } | Insn::Adr { .. } | Insn::Ld { size: 3, .. } | Insn::AddSubImm { .. } | Insn::Hint { .. }), _)
                    if a == t || !self.starts.contains(&a) => {}
                _ => return None,
            }
        }
        None
    }

    /// True if the function at `entry` is certainly not a Swift async function: some way out of it is a `ret` or a
    /// tail call to an import that is not async, and nothing reached marks it async.
    ///
    /// x86 code enters lifted functions through aot_enter, which has to return the way the caller expects. A
    /// swifttailcc (async) callee on x86_64 pops its stack argument area, 8 bytes at least, and its caller re-reserves
    /// 8 with `sub rsp, 8` right after the call, so aot_enter pops after a call followed by those bytes (aot_pop.h). An ordinary call can be followed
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
        use crate::decode::LogOp;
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

/// Program::arg_scan's result.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct ArgScan {
    pub x6: bool,
    pub x7: bool,
    /// (offset from the sp at entry, bytes, integer load), sorted
    pub loads: Vec<(i64, i64, bool)>,
    pub words: i64,
}

impl Program {
    /// How many bytes the x86_64 twin of the async function at `entry` pops when it returns, as far as its code shows:
    /// a lower bound, 8 at least. An argument nothing reads stays unseen; rt/aot_pop.h finds the exact number at run
    /// time and uses this one where it has nothing better.
    ///
    /// arm64 passes 8 integer words in registers, x86_64 6, so x6 and x7 and every word of the arm stack area are
    /// on the x86_64 stack, in an area of 16n + 8 bytes (callee-pop, so rsp stays aligned). What counts as
    /// evidence: x6 or x7 read before anything is written to it, a load from above the stack pointer the function was
    /// entered with, and a jump out with the stack pointer above that (it popped its own arm area).
    pub fn async_pop(&self, imports: &[crate::macho::Import], entry: u64) -> u64 {
        let a = self.arg_scan(imports, entry);
        let (x6, x7, words) = (a.x6, a.x7, a.words);
        let int_slot = a.loads.iter().any(|l| l.2);
        let slots: BTreeSet<i64> = a.loads.iter().map(|l| l.0).collect();
        // integer words on the arm stack mean that x6 and x7 are arguments too; doubles spill on their own
        let regs = if int_slot || x7 { 2 } else { x6 as u64 };
        let s = regs + words.max(slots.len() as i64) as u64;
        8 * (s.max(1) | 1)
    }

    /// What the function at `entry` reads of what its caller passed beyond the registers x0..x5: x6, x7 (read before
    /// written), and loads from its incoming stack area (offset from the entry sp, size, integer load), plus the words
    /// a jump out shows it popped. A lower bound: an argument nothing reads does not show.
    pub fn arg_scan(&self, imports: &[crate::macho::Import], entry: u64) -> ArgScan {
        // a place in the code with what is known there: where sp and x29 are relative to the entry's sp, and whether
        // x6 and x7 still hold what the caller passed
        type At = (u64, Option<i64>, Option<i64>, bool, bool);
        let mut todo: Vec<At> = vec![(entry, Some(0), None, true, true)];
        let mut seen = BTreeSet::new();
        let (mut x6, mut x7) = (false, false);
        let mut loads: BTreeSet<(i64, i64, bool)> = BTreeSet::new();
        let mut words = 0i64;
        while let Some(at) = todo.pop() {
            if seen.len() >= 4096 || !seen.insert(at) {
                continue;
            }
            let (a, sp, fp, in6, in7) = at;
            let Some((_, ins)) = self.insns.get(&a) else { continue };
            let mut r = vec![];
            reads(ins, &mut r);
            x6 |= in6 && r.contains(&6);
            x7 |= in7 && r.contains(&7);
            let mut load = |rn: u8, off: i64, size: i64, int: bool| {
                let base = match rn {
                    SP => sp,
                    29 => fp,
                    _ => None,
                };
                if let Some(o) = base.map(|b| b + off).filter(|o| (0..1024).contains(o)) {
                    loads.insert((o, size, int));
                    words = words.max((o + size + 7) / 8);
                }
            };
            match *ins {
                Insn::Ld { size, rn, addr: Addr::Imm { off, mode }, .. } => {
                    load(rn, if mode == Mode::Post { 0 } else { off }, 1 << size, true)
                }
                Insn::VLd { size, rn, addr: Addr::Imm { off, mode }, .. } => {
                    load(rn, if mode == Mode::Post { 0 } else { off }, 1 << size, false)
                }
                Insn::Ldp { sz, rn, off, mode, .. } | Insn::VLdp { sz, rn, off, mode, .. } => {
                    let (n, o) = (1i64 << sz, if mode == Mode::Post { 0 } else { off });
                    let int = matches!(ins, Insn::Ldp { .. });
                    load(rn, o, n, int);
                    load(rn, o + n, n, int);
                }
                _ => {}
            }
            let mut w = vec![];
            writes(ins, &mut w);
            let call = matches!(ins, Insn::Bl { .. } | Insn::Blr { .. });
            let (in6, in7) = (in6 && !call && !w.contains(&6), in7 && !call && !w.contains(&7));
            let moved = |r: u8, old: Option<i64>| sp_moved(ins, &w, r, sp, fp, old);
            let (mut sp, mut fp) = (moved(SP, sp), moved(29, fp));
            if let Insn::Bl { off } = *ins {
                let t = (a as i64 + off) as u64;
                if self.stub_import(t).is_none() {
                    if let Some((d, f)) = self.helper_effect(t) {
                        let before = sp;
                        sp = before.zip(d).map(|(s, d)| s + d);
                        if let Some(f) = f {
                            fp = before.zip(f).map(|(s, f)| s + f);
                        }
                    }
                }
            }
            // a frame pointer at or above the stack pointer the function was entered with points into the caller's
            // frame: what is known about sp is wrong (something not followed here moved it), so nothing is
            if fp != at.2 && fp.is_some_and(|f| f >= 0) {
                (sp, fp) = (None, None);
            }
            let next = a + 4;
            let fall = |todo: &mut Vec<At>| {
                if !self.starts.contains(&next) {
                    todo.push((next, sp, fp, in6, in7));
                }
            };
            // a jump out of the function: what it popped of its own area, less what it set up for the next one
            let mut out = || words = words.max(sp.unwrap_or(0) / 8 - 1);
            match *ins {
                Insn::B { off } => {
                    let t = (a as i64 + off) as u64;
                    match self.stub_import(t) {
                        Some(i) if async_import(&imports[i].name) => out(),
                        Some(_) => {}
                        None => todo.push((t, sp, fp, in6, in7)),
                    }
                }
                Insn::Br { .. } => match self.resolved.get(&a) {
                    Some(Resolved::Table(ts)) => todo.extend(ts.iter().map(|&t| (t, sp, fp, in6, in7))),
                    _ => out(),
                },
                Insn::Bcond { off, .. } | Insn::Cbz { off, .. } | Insn::Tbz { off, .. } => {
                    todo.push(((a as i64 + off) as u64, sp, fp, in6, in7));
                    fall(&mut todo);
                }
                Insn::Ret { .. } | Insn::Exc { kind: ExcKind::Brk | ExcKind::Hlt | ExcKind::Udf, .. } | Insn::Eret | Insn::Unsup(_) => {}
                _ => fall(&mut todo),
            }
        }
        ArgScan { x6, x7, loads: loads.into_iter().collect(), words }
    }

    /// What a short helper the code calls with `bl` does to sp and x29 (LLVM's outlined code: a Swift async prologue
    /// whose `sub sp` and frame setup sit in an OUTLINED_FUNCTION, WallpaperAgent): (sp at its `ret` relative to sp at the
    /// call, x29 if it writes it, relative to the same). None for anything that is not straight code up to a `ret`: an
    /// ordinary function, which puts sp back.
    fn helper_effect(&self, t: u64) -> Option<(Option<i64>, Option<Option<i64>>)> {
        let (mut sp, mut fp, mut fpw) = (Some(0i64), None, false);
        for i in 0..32 {
            let a = t + 4 * i;
            if i > 0 && self.starts.contains(&a) {
                return None;
            }
            let (_, ins) = self.insns.get(&a)?;
            match ins {
                Insn::Ret { .. } => return Some((sp, fpw.then_some(fp))),
                Insn::B { .. } | Insn::Bl { .. } | Insn::Br { .. } | Insn::Blr { .. } | Insn::Bcond { .. } | Insn::Cbz { .. } | Insn::Tbz { .. } => {
                    return None
                }
                Insn::Exc { .. } | Insn::Eret | Insn::Unsup(_) => return None,
                _ => {}
            }
            let mut w = vec![];
            writes(ins, &mut w);
            let nsp = sp_moved(ins, &w, SP, sp, fp, sp);
            let nfp = sp_moved(ins, &w, 29, sp, fp, fp);
            fpw |= w.contains(&29) || nfp != fp;
            (sp, fp) = (nsp, nfp);
        }
        None
    }

    /// The entry word aot_enter gets for the function at `start`, entry `e` of its unit: bit 32 for a function that is
    /// certainly not async (returns_plainly), else bits 40..47 with the words an async one pops at least (async_pop).
    pub fn entry_word(&self, imports: &[crate::macho::Import], start: u64, e: usize) -> u64 {
        if self.returns_plainly(imports, start) {
            return e as u64 | 1 << 32;
        }
        e as u64 | (self.async_pop(imports, start) / 8).min(255) << 40
    }
}

/// Where register `r` (sp or x29) is after `ins`, relative to the same origin as `sp` and `fp` before it (`old` is its
/// value before): None once it is something not tracked.
fn sp_moved(ins: &Insn, w: &[u8], r: u8, sp: Option<i64>, fp: Option<i64>, old: Option<i64>) -> Option<i64> {
    match *ins {
        Insn::AddSubImm { sub, rd, rn, imm, .. } if rd == r => {
            let base = match rn {
                SP => sp,
                29 => fp,
                _ => None,
            };
            base.map(|b| if sub { b - imm as i64 } else { b + imm as i64 })
        }
        Insn::Ld { rn, addr: Addr::Imm { off, mode }, .. }
        | Insn::St { rn, addr: Addr::Imm { off, mode }, .. }
        | Insn::VLd { rn, addr: Addr::Imm { off, mode }, .. }
        | Insn::VSt { rn, addr: Addr::Imm { off, mode }, .. }
        | Insn::Ldp { rn, off, mode, .. }
        | Insn::Stp { rn, off, mode, .. }
        | Insn::VLdp { rn, off, mode, .. }
        | Insn::VStp { rn, off, mode, .. }
            if rn == r && mode != Mode::Offset =>
        {
            old.map(|b| b + off)
        }
        _ if w.contains(&r) => None,
        _ => old,
    }
}

/// The registers `ins` reads, for the places an argument can be read from (the rare atomics are left out: a missing one
/// only makes async_pop's lower bound lower).
fn reads(ins: &Insn, out: &mut Vec<u8>) {
    match *ins {
        Insn::Ld { rn, addr, .. } | Insn::VLd { rn, addr, .. } | Insn::VSt { rn, addr, .. } => {
            out.push(rn);
            if let Addr::Reg { rm, .. } = addr {
                out.push(rm)
            }
        }
        Insn::Ldp { rn, .. } | Insn::VLdp { rn, .. } | Insn::VStp { rn, .. } => out.push(rn),
        Insn::Adr { .. } | Insn::Adrp { .. } | Insn::MovW { .. } | Insn::Mrs { .. } => {}
        Insn::Ldex { .. } | Insn::Stex { .. } | Insn::Ldar { .. } | Insn::Atomic { .. } | Insn::Cas { .. } | Insn::Casp { .. } => {}
        _ => {
            ins.reg_uses(&mut |r| out.push(r));
            let mut w = vec![];
            writes(ins, &mut w);
            // reg_uses names a destination once as well; a store's base that it also writes back is a read
            if !matches!(ins, Insn::St { .. } | Insn::Stp { .. }) {
                for d in w {
                    if let Some(i) = out.iter().position(|&r| r == d) {
                        out.remove(i);
                    }
                }
            }
        }
    }
}

/// A value resolve_indirect tracks in a register.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum V {
    Unk,
    Const(u64),
    /// value loaded from a bound GOT slot
    Got(usize),
    /// table entry: table base, entry size log2, signed
    Ent { tab: u64, lg: u8, signed: bool },
    /// base + (entry << sh)
    Tgt { base: u64, tab: u64, lg: u8, signed: bool, sh: u8 },
    /// code address + (unknown index << 2): one of the instructions from there on
    Row { base: u64 },
}

/// What a load reads: base register (None: the pc), offset, bytes (one element for an indexed one).
fn loads(i: &Insn) -> Option<(Option<u8>, i64, u64)> {
    let at = |rn: u8, addr: &Addr, len: u64| match *addr {
        Addr::Imm { off, mode } => Some((Some(rn), if mode == Mode::Post { 0 } else { off }, len)),
        Addr::Reg { .. } => Some((Some(rn), 0, len)),
        Addr::Lit { off } => Some((None, off, len)),
    };
    match i {
        Insn::Ld { size, rn, addr, .. } | Insn::VLd { size, rn, addr, .. } => at(*rn, addr, 1 << size),
        Insn::VLdp { sz, rn, off, mode, .. } => Some((Some(*rn), if *mode == Mode::Post { 0 } else { *off }, 2 << sz)),
        Insn::Ldp { rn, off, mode, .. } => Some((Some(*rn), if *mode == Mode::Post { 0 } else { *off }, 8)),
        Insn::LdMul { store: false, selem, rpt, q, rn, .. } => Some((Some(*rn), 0, (*selem as u64 * *rpt as u64) << (3 + *q as u8))),
        Insn::LdRep { selem, size, rn, .. } | Insn::LdLane { store: false, selem, size, rn, .. } => Some((Some(*rn), 0, (*selem as u64) << size)),
        _ => None,
    }
}

/// The value each write (address, register) left, from one scan of resolve_indirect.
type DefVals = HashMap<(u64, u8), V>;

impl Program {
    fn calls(&self) -> Calls {
        let mut c = Calls::default();
        let mut never: HashMap<u64, bool> = HashMap::new();
        let mut frag = HashMap::new();
        let mut defs = vec![];
        for (&a, (_, ins)) in &self.insns {
            let Insn::Bl { off } = *ins else { continue };
            let t = (a as i64 + off) as u64;
            if !self.insns.contains_key(&t) {
                continue;
            }
            if self.never_returns(t, 0, &mut never) {
                c.noret.insert(a);
                continue;
            }
            // up to 32 instructions that fall through to a `ret`: their writes
            let mut mask = 0u32;
            let mut x = t;
            let ok = loop {
                if x >= t + 32 * 4 {
                    break false;
                }
                let Some((_, i)) = self.insns.get(&x) else { break false };
                match i {
                    Insn::Ret { .. } => break true,
                    Insn::B { .. } | Insn::Bcond { .. } | Insn::Cbz { .. } | Insn::Tbz { .. } | Insn::Br { .. } | Insn::Bl { .. } | Insn::Blr { .. } | Insn::Exc { .. } | Insn::Eret | Insn::Unsup(_) => break false,
                    _ => {}
                }
                defs.clear();
                writes(i, &mut defs);
                for &d in &defs {
                    if d < 31 {
                        mask |= 1 << d;
                    }
                }
                x += 4;
            };
            if ok {
                c.clobbers.insert(a, mask);
                c.helpers.insert(a);
                continue;
            }
            // any other callee keeps x19..x28, but for a fragment of the machine outliner, which may set one for its caller
            // and end in a call: `ldr x20, [x8, #40]; mov w0, #2; b scratch`
            let kept = self.sets_kept(t, 0, &mut frag).0;
            if kept != 0 {
                c.clobbers.insert(a, 0x7ffff | kept);
            }
        }
        c
    }

    /// Of x19..x28: the ones the code at `t` changes for its caller, that is writes without having stored them on the
    /// stack before, and the ones it leaves stored there (an outlined prologue). Along the way that takes no conditional
    /// branch, for 64 instructions: a function saves what it uses before that. A load is a restore only from the place the
    /// register was saved to: plist's read_xml_event loads a local into x23, which it had saved, writes it again, and
    /// counted as changing it. Its callers lost the table base they keep there, and the update helper stopped at its
    /// first property list.
    fn sets_kept(&self, t: u64, depth: u32, memo: &mut HashMap<u64, (u32, u32)>) -> (u32, u32) {
        const KEPT: u32 = 0x1ff8_0000;
        if let Some(&v) = memo.get(&t) {
            return v;
        }
        memo.insert(t, (0, 0)); // a cycle
        let (mut set, mut saved, mut x, mut end) = (0u32, 0u32, t, false);
        let mut defs = vec![];
        // how far sp has moved, and where from there each saved register lies; None: not known, any load may be the restore
        let (mut sp, mut places) = (Some(0i64), [None::<i64>; 32]);
        // the address a load or store through sp uses; moves sp as it does
        let slot = |sp: &mut Option<i64>, off: i64, mode: Mode| {
            let (old, new) = (*sp, sp.map(|s| s + off));
            if mode != Mode::Offset {
                *sp = new;
            }
            if mode == Mode::Post { old } else { new }
        };
        for _ in 0..64 {
            let Some((_, i)) = self.insns.get(&x) else { break };
            let pair = |a: u8, b: u8| (1u32 << (a & 31) | 1 << (b & 31)) & KEPT;
            match *i {
                Insn::Ret { .. } => {
                    end = true;
                    break;
                }
                Insn::Br { .. } | Insn::Eret | Insn::Unsup(_) => break,
                Insn::B { off } => {
                    x = (x as i64 + off) as u64;
                    continue;
                }
                Insn::Bl { off } if depth < 3 => {
                    let (w, s) = self.sets_kept((x as i64 + off) as u64, depth + 1, memo);
                    set |= w & !saved;
                    saved |= s;
                    if w | s != 0 {
                        // an outlined prologue moves sp
                        sp = None;
                    }
                }
                Insn::St { size: 3, rt, rn: SP, addr: Addr::Imm { off, mode } } => {
                    let at = slot(&mut sp, off, mode);
                    if pair(rt, rt) & !set & !saved != 0 {
                        saved |= pair(rt, rt);
                        places[rt as usize] = at;
                    }
                }
                Insn::Stp { sz: 3, rt, rt2, rn: SP, off, mode } => {
                    let at = slot(&mut sp, off, mode);
                    for (r, at) in [(rt, at), (rt2, at.map(|a| a + 8))] {
                        if pair(r, r) & !set & !saved != 0 {
                            saved |= pair(r, r);
                            places[r as usize] = at;
                        }
                    }
                }
                // back from the stack, or something else that is loaded into a register that is saved
                Insn::Ld { size: 3, rt, rn: SP, addr: Addr::Imm { off, mode }, .. } if pair(rt, rt) & !saved == 0 => {
                    let at = slot(&mut sp, off, mode);
                    if pair(rt, rt) != 0 && (at.is_none() || places[rt as usize].is_none() || at == places[rt as usize]) {
                        saved &= !pair(rt, rt);
                    }
                }
                Insn::Ldp { sz: 3, rt, rt2, rn: SP, off, mode, .. } if pair(rt, rt2) & !saved == 0 => {
                    let at = slot(&mut sp, off, mode);
                    for (r, at) in [(rt, at), (rt2, at.map(|a| a + 8))] {
                        if pair(r, r) != 0 && (at.is_none() || places[r as usize].is_none() || at == places[r as usize]) {
                            saved &= !pair(r, r);
                        }
                    }
                }
                ref i => {
                    defs.clear();
                    writes(i, &mut defs);
                    set |= defs.iter().filter(|&&d| d < 31).fold(0, |m, &d| m | 1 << d) & KEPT & !saved;
                    match *i {
                        Insn::AddSubImm { sf: true, sub, rd: SP, rn: SP, imm, .. } => sp = sp.map(|s| if sub { s - imm as i64 } else { s + imm as i64 }),
                        Insn::Ldp { rn: SP, off, mode, .. } | Insn::Stp { rn: SP, off, mode, .. } | Insn::VLdp { rn: SP, off, mode, .. } | Insn::VStp { rn: SP, off, mode, .. } => {
                            slot(&mut sp, off, mode);
                        }
                        Insn::Ld { rn: SP, addr: Addr::Imm { off, mode }, .. }
                        | Insn::St { rn: SP, addr: Addr::Imm { off, mode }, .. }
                        | Insn::VLd { rn: SP, addr: Addr::Imm { off, mode }, .. }
                        | Insn::VSt { rn: SP, addr: Addr::Imm { off, mode }, .. } => {
                            slot(&mut sp, off, mode);
                        }
                        _ if defs.contains(&SP) => sp = None,
                        _ => {}
                    }
                }
            }
            x += 4;
        }
        let v = (set, if end { saved } else { 0 });
        memo.insert(t, v);
        v
    }

    /// True if no path of the function at `f` returns: no `ret`, `br` or jump out of its range, and its last
    /// instruction does not fall into the next function (a trap, a jump back, or a call to such a function).
    fn never_returns(&self, f: u64, depth: u32, memo: &mut HashMap<u64, bool>) -> bool {
        if let Some(&v) = memo.get(&f) {
            return v;
        }
        if depth > 8 || !self.starts.contains(&f) {
            return false;
        }
        memo.insert(f, false); // a cycle counts as returning
        let e = self.range_end(f);
        let mut last = None;
        for (&a, (_, ins)) in self.insns.range(f..e) {
            match *ins {
                Insn::Ret { .. } | Insn::Br { .. } | Insn::Eret => return false,
                Insn::B { off } | Insn::Bcond { off, .. } | Insn::Cbz { off, .. } | Insn::Tbz { off, .. } => {
                    let t = (a as i64 + off) as u64;
                    if t < f || t >= e {
                        return false;
                    }
                }
                _ => {}
            }
            last = Some((a, ins));
        }
        let Some((a, ins)) = last else { return false };
        // nothing after the last instruction belongs to the function
        if a + 4 != e && self.insns.range(a + 4..e).next().is_some() {
            return false;
        }
        let v = match *ins {
            Insn::B { .. } => true,
            Insn::Exc { kind: crate::decode::ExcKind::Udf | crate::decode::ExcKind::Brk, .. } => true,
            Insn::Bl { off } => self.never_returns((a as i64 + off) as u64, depth + 1, memo),
            _ => false,
        };
        memo.insert(f, v);
        v
    }
}

/// General registers an instruction writes (approximate; used only to kill tracked values).
/// The general registers an instruction may change, calls and system calls included (x0..x18 and x30).
fn defs_of(a: u64, ins: &Insn, calls: &Calls, out: &mut Vec<u8>) {
    writes(ins, out);
    if let Insn::Bl { .. } = ins {
        if calls.noret.contains(&a) {
            // nothing after it runs: its writes reach nothing
            out.clear();
            return;
        }
        if let Some(&mask) = calls.clobbers.get(&a) {
            out.extend((0..31u8).filter(|&k| mask >> k & 1 != 0));
            out.push(30);
            out.retain(|&d| d != ZR);
            return;
        }
    }
    if matches!(ins, Insn::Bl { .. } | Insn::Blr { .. } | Insn::Exc { .. }) {
        out.extend(0..19u8);
        out.push(30);
    }
    out.retain(|&d| d != ZR);
}

/// What resolve_indirect knows about the image's direct calls to its own functions, by call address. `clobbers`: the
/// registers a short callee that only falls through to its `ret` may write (LLVM's outlined helpers, which the caller
/// counts on to keep the rest: Chiri keeps a table target in x12 across `bl OUTLINED_FUNCTION`). `helpers`: the calls to
/// such a callee, whose instructions the scan can go through in the caller's place. `noret`: calls to
/// a function no path of which returns (a Rust panic wrapper: the next instruction is only reached by jumps; neohtop
/// has one between a table base and its loop).
#[derive(Default)]
struct Calls {
    clobbers: HashMap<u64, u32>,
    helpers: std::collections::HashSet<u64>,
    noret: std::collections::HashSet<u64>,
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
    fn saturating_adds_set_the_flag_where_fpsr_is_read() {
        const SQADD: u32 = 0x4ea1_0c00; // sqadd v0.4s, v0.4s, v1.4s
        const MRS_FPSR: u32 = 0xd53b_4420; // mrs x0, fpsr
        let first = |code: &[u32]| Program::build(&image(code)).insns[&CODE].1.clone();
        assert!(matches!(first(&[SQADD, RET]), Insn::VInt { op: IOp::Sqadd, .. }));
        assert_eq!(first(&[SQADD, MRS_FPSR, RET]), Insn::VInterp { word: SQADD });
    }

    #[test]
    fn an_outlined_fragment_that_ends_in_a_call_may_set_x20() {
        // 0: adrp x20, got  1: ldr x20, [x20, #0x10]  2: bl 5  3: blr x20  4: ret  5: ldr x20, [x8, #40]  6: b 7  7: mov w0, #1; ret
        let code = |five: u32| [0x9000_0034, 0xf940_0a94, 0x9400_0003, 0xd63f_0280, RET, five, 0x1400_0001, 0x5280_0020, RET];
        assert!(Program::build(&image(&code(0xf940_1514))).resolved.is_empty());
        // with `ldr x9, [x8, #40]` there x20 is the caller's
        assert!(matches!(Program::build(&image(&code(0xf940_1509))).resolved.get(&(CODE + 12)), Some(Resolved::Import(0))));
        // a function that saves x20 first: 5: stp x20, x19, [sp, #-16]!  6: mov x20, x0  7: ldp x20, x19, [sp], #16; b 9; 9: mov w0, #1; ret
        let saves = [0x9000_0034, 0xf940_0a94, 0x9400_0003, 0xd63f_0280, RET, 0xa9bf_4ff4, 0xaa00_03f4, 0xa8c1_4ff4, 0x1400_0001, 0x5280_0020, RET];
        assert!(matches!(Program::build(&image(&saves)).resolved.get(&(CODE + 12)), Some(Resolved::Import(0))));
    }

    #[test]
    fn a_function_pointer_variable_that_starts_as_an_import_is_no_import() {
        // `int (*op)(int) = toupper;` in __data: the program may store another function there
        let mut m = image(&[ADRP_X8_GOT, LDR_X8_SLOT, BLR_X8, RET]);
        let slot = *m.fixups.iter().find(|f| matches!(f.1, Fixup::Bind { .. })).unwrap().0;
        assert!(matches!(Program::build(&m).resolved.get(&(CODE + 8)), Some(Resolved::Import(0))));
        m.segs[1].name = "__DATA".into();
        m.segs[1].sects.push(Sect {
            seg: "__DATA".into(),
            name: "__data".into(),
            addr: slot & !0xff,
            size: 0x100,
            offset: 0,
            align: 0,
            flags: 0,
            reserved1: 0,
            reserved2: 0,
            reserved3: 0,
        });
        assert!(Program::build(&m).resolved.is_empty());
    }

    #[test]
    fn a_short_function_before_the_first_stub_is_no_stub() {
        // `ret` (or a tail call) as the last function of __text, then a stub: adrp, ldr, br
        let p = Program::build(&image(&[RET, ADRP_X8_GOT, LDR_X8_SLOT, 0xd61f_0100]));
        assert_eq!(p.stub_import(CODE + 4), Some(0));
        assert_eq!(p.stub_import(CODE), None);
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
    fn jump_table_cases_stay_in_their_function() {
        // A table with no bound before it (an enum's tag) is read until an entry fails; the bytes after it made targets
        // in the next function, and the two (in KeyEcho thousands) became one unit.
        //   A: 0: adrp x8, table page  1: add x8, x8, #0x100  2: ldrb w9, [x8, x1]  3: adr x10, 6
        //      4: add x10, x10, x9, lsl #2  5: br x10  6: ret  7: ret      B: 8: ret  9: ret
        let code = [0x9000_0028, 0x9104_0108, 0x3861_6909, 0x1000_006a, 0x8b09_094a, 0xd61f_0140, RET, RET, RET, RET];
        let mut m = image(&code);
        m.func_starts.push(CODE + 32);
        let table = 0x1_0000_4100u64;
        m.data[0x4100..0x4104].copy_from_slice(&[0, 1, 2, 3]);
        m.segs[1].sects.push(Sect {
            seg: "__DATA_CONST".into(),
            name: "__const".into(),
            addr: table,
            size: 4,
            offset: 0x4100,
            align: 0,
            flags: 0,
            reserved1: 0,
            reserved2: 0,
            reserved3: 0,
        });
        let p = Program::build(&m);
        match p.resolved.get(&(CODE + 20)) {
            Some(Resolved::Table(t)) => assert_eq!(t, &vec![CODE + 24, CODE + 28]),
            other => panic!("br x10 not resolved to the table: {:?}", other.is_some()),
        }
        assert_ne!(p.unit_of[&CODE], p.unit_of[&(CODE + 32)]);
    }

    #[test]
    fn constants_a_load_reads_are_no_function() {
        // tract's sigmoid: 0: adr x2, 4  1: ld1 {v0.4s-v3.4s}, [x2]  2: ret  3: nop  4..: 16 floats, listed as a function
        let mut code = vec![0x1000_0082, 0x4c40_2840, RET, 0xd503_201f];
        code.extend([0xc194_cccd; 16]);
        code.push(RET);
        let mut m = image(&code);
        m.func_starts.extend([CODE + 16, CODE + 80]);
        let p = Program::build(&m);
        assert!(!p.starts.contains(&(CODE + 16)) && p.starts.contains(&(CODE + 80)));
        assert!(p.data.contains(&(CODE + 16, CODE + 80)));
        // the same bytes where a call goes: a function that something reads, and it stays one
        code[3] = 0x9400_0001;
        code[4] = RET;
        code[2] = 0xd503_201f;
        let mut m = image(&code);
        m.func_starts.push(CODE + 16);
        assert!(Program::build(&m).starts.contains(&(CODE + 16)));
    }

    #[test]
    fn a_row_of_branches_is_a_jump_table() {
        // tract's matrix kernels: 0: adr x3, 3  1: add x3, x3, x2, lsl #2  2: br x3  3: b 6  4: b 7  5: b 6  6: ret  7: ret
        let row = [0x1000_0063, 0x8b02_0863, 0xd61f_0060, 0x1400_0003, 0x1400_0003, 0x1400_0001, RET, RET];
        let p = Program::build(&image(&row));
        match p.resolved.get(&(CODE + 8)) {
            Some(Resolved::Table(t)) => assert_eq!(t, &vec![CODE + 12, CODE + 16, CODE + 20]),
            other => panic!("br x3 not resolved to the row: {:?}", other.is_some()),
        }
        // the same into other code: nothing says where that ends
        let mut other = row;
        other[3] = 0xd503_201f;
        assert!(!p.resolved.is_empty() && Program::build(&image(&other)).resolved.get(&(CODE + 8)).is_none());
    }

    #[test]
    fn two_loops_with_back_to_back_tables_both_resolve() {
        // Look (a parser's switch over a byte, inlined into two versions of one loop). Neither table resolved, and at
        // run time a case "is not a known function start".
        // Loop 1 keeps its table base in x19 across a call. The start reaches loop 2's `br x10` without passing
        // x19's load, and that `br` counted as a jump that may go anywhere, so x19 was unknown at loop 1's head.
        // Loop 2's base is in x8, set before a branch into the loop, whose head comes right after the table's `adr`
        // base (a case). The call in loop 1 writes x8 and reaches loop 1's `br x9`; and table 1, read on into table 2
        // (they lie back to back), gets a case at loop 2's first instruction: a path that skips x8's load.
        //    0: cbz x0, 12      1: adrp x19, tables      2: add x19, x19, #0x100
        //    3: bl 23           4: adr x9, 8             5: ldrh w10, [x19, x8, lsl #1]  6: add x9, x9, x10, lsl #2
        //    7: br x9           8: cbnz x0, 3            9: ret                          10, 11: nop
        //   12: adrp x8, tables 13: add x8, x8, #0x104   14: b 16
        //   15: cbz x0, 21     16: adr x10, 15          17: ldrh w11, [x8, x9, lsl #1]  18: add x10, x10, x11, lsl #2
        //   19: br x10         20: nop                  21: ret                         22: b 15
        //   23: ret (the callee)
        // table 1 (x19) = [0, 1]: 8, 9; table 2 (x8) = [0, 7]: 15, 22 (read from table 1's base: 8, 15)
        const NOP: u32 = 0xd503_201f;
        let code = [
            cbz_x0(12),
            0x9000_0033,
            0x9104_0273,
            0x9400_0014,
            0x1000_0089,
            0x7868_7a6a,
            0x8b0a_0929,
            0xd61f_0120,
            cbnz_x0(-5),
            RET,
            NOP,
            NOP,
            0x9000_0028,
            0x9104_1108,
            b(2),
            cbz_x0(6),
            0x10ff_ffea,
            0x7869_790b,
            0x8b0b_094a,
            0xd61f_0140,
            NOP,
            RET,
            b(-7),
            RET,
        ];
        let mut m = image(&code);
        for (k, v) in [0u8, 0, 1, 0, 0, 0, 7, 0].into_iter().enumerate() {
            m.data[0x4100 + k] = v;
        }
        m.segs[1].sects.push(Sect {
            seg: "__DATA_CONST".into(),
            name: "__const".into(),
            addr: 0x1_0000_4100,
            size: 8,
            offset: 0x4100,
            align: 1,
            flags: 0,
            reserved1: 0,
            reserved2: 0,
            reserved3: 0,
        });
        let p = Program::build(&m);
        let at = |i: u64| CODE + 4 * i;
        for (br, cases) in [(7, [8, 9]), (19, [15, 22])] {
            match p.resolved.get(&at(br)) {
                Some(Resolved::Table(t)) => assert_eq!(t, &cases.map(at).to_vec(), "br at {br}"),
                other => panic!("br at {br} not resolved to its table: {:?}", other.is_some()),
            }
        }
    }

    #[test]
    fn table_base_set_again_with_the_same_value_stays_known() {
        // switchhosts: the loop's cases reuse the base register (x20) and set it to the table again (adrp/add) before
        // going round; with only the first write counted, x20 was unknown at the loop head and the case at run time
        // "is not a known function start".
        //    0: adrp x20, table  1: add x20, x20, #0x100  2: ldrb w8, [x19]  3: adr x9, 7
        //    4: ldrh w10, [x20, x8, lsl #1]  5: add x9, x9, x10, lsl #2  6: br x9
        //    7: ldr x20, [x22, #0x10]  8: cbz x20, 12  9: adrp x20, table  10: add x20, x20, #0x100  11: b 2  12: ret
        // table = [0, 5]: 7, 12
        let code = [
            0x9000_0034,
            0x9104_0294,
            0x3940_0268,
            0x1000_0089,
            0x7868_7a8a,
            0x8b0a_0929,
            0xd61f_0120,
            0xf940_0ad4,
            0xb400_0094,
            0x9000_0034,
            0x9104_0294,
            b(-9),
            RET,
        ];
        let mut m = image(&code);
        m.data[0x4100..0x4104].copy_from_slice(&[0, 0, 5, 0]);
        m.segs[1].sects.push(Sect {
            seg: "__DATA_CONST".into(),
            name: "__const".into(),
            addr: 0x1_0000_4100,
            size: 4,
            offset: 0x4100,
            align: 1,
            flags: 0,
            reserved1: 0,
            reserved2: 0,
            reserved3: 0,
        });
        let p = Program::build(&m);
        match p.resolved.get(&(CODE + 24)) {
            Some(Resolved::Table(t)) => assert_eq!(t, &vec![CODE + 28, CODE + 48]),
            other => panic!("br x9 not resolved to the table: {:?}", other.is_some()),
        }
    }

    /// A program with code at CODE, these function starts and a jump table (`table`) at 0x100004100.
    fn with_table(code: &[u32], starts: &[u64], table: &[u8]) -> Program {
        let mut m = image(code);
        m.func_starts = starts.to_vec();
        m.data[0x4100..0x4100 + table.len()].copy_from_slice(table);
        m.segs[1].sects.push(Sect {
            seg: "__DATA_CONST".into(),
            name: "__const".into(),
            addr: 0x1_0000_4100,
            size: table.len() as u64,
            offset: 0x4100,
            align: 0,
            flags: 0,
            reserved1: 0,
            reserved2: 0,
            reserved3: 0,
        });
        Program::build(&m)
    }

    #[test]
    fn goto_over_label_differences_takes_its_base_from_a_constant() {
        // clang's `static const int t[] = {&&x - &&x, &&y - &&x, &&z - &&x}; goto *(&&x + t[k]);`
        //   0: adrp x8, table  1: add x8, x8, #0x100  2: ldrsw x8, [x8, w0, sxtw #2]  3: adrp x9, slot
        //   4: ldr x9, [x9, #0x120] (&&x)  5: add x8, x9, x8  6: br x8  7: x: mov w0, #1  8: y: nop  9: z: ret
        let code = [0x9000_0028, 0x9104_0108, 0xb8a0_d908, 0x9000_0029, 0xf940_9129, 0x8b08_0128, 0xd61f_0100, 0x5280_0020, 0xd503_201f, RET];
        let mut m = image(&code);
        let (tab, slot, x) = (0x1_0000_4100u64, 0x1_0000_4120u64, CODE + 28);
        for (i, d) in [0u32, 4, 8, 1 << 20].iter().enumerate() {
            m.data[0x4100 + 4 * i..0x4104 + 4 * i].copy_from_slice(&d.to_le_bytes());
        }
        m.fixups.insert(slot, Fixup::Rebase { target: x, high8: 0 });
        m.segs[1].sects.push(Sect {
            seg: "__DATA_CONST".into(),
            name: "__const".into(),
            addr: tab,
            size: 0x28,
            offset: 0x4100,
            align: 0,
            flags: 0,
            reserved1: 0,
            reserved2: 0,
            reserved3: 0,
        });
        let p = Program::build(&m);
        assert!(matches!(p.resolved.get(&(CODE + 24)), Some(Resolved::Table(t)) if *t == [x, x + 4, x + 8]));
        assert!(!p.starts.contains(&x));
        // with a second pointer to the label it may be reached some other way: it stays a function of its own
        m.fixups.insert(slot + 0x100, Fixup::Rebase { target: x, high8: 0 });
        assert!(Program::build(&m).starts.contains(&x));
    }

    #[test]
    fn table_base_hoisted_out_of_the_loop_and_set_again_after_a_call() {
        // PCRE2's find_minlength: the base is set by adr once, before the loop (hoisted), and set again by the same adr
        // after a case's call, which clobbers it; another case goes round without touching it. Main had the dispatch
        // unresolved (nj-test: "indirect branch ... is not a known function start"); #238's same-value rule resolves it.
        //   0: adr x15, table  1: ldrb w8, [x19]  2: cmp w8, #1  3: b.hi 12  4: adr x9, 8
        //   5: ldrh w10, [x15, x8, lsl #1]  6: add x9, x9, x10, lsl #2  7: br x9
        //   8: bl 13  9: adr x15, table  10: b 1  11: b 1  12: ret  13: ret (another function)
        // table = [0, 3]: 8, 11
        let adr = |rd: u32, at: u64, to: u64| {
            let imm = to as i64 - (CODE + 4 * at) as i64;
            0x1000_0000 | ((imm as u32 & 3) << 29) | ((((imm >> 2) as u32) & 0x7_ffff) << 5) | rd
        };
        let table = 0x1_0000_4100;
        let code = [
            adr(15, 0, table),
            0x3940_0268,
            0x7100_051f,
            0x5400_0128,
            adr(9, 4, CODE + 32),
            0x7868_79ea,
            0x8b0a_0929,
            0xd61f_0120,
            0x9400_0005,
            adr(15, 9, table),
            b(-9),
            b(-10),
            RET,
            RET,
        ];
        let p = with_table(&code, &[CODE, CODE + 52], &[0, 0, 3, 0]);
        match p.resolved.get(&(CODE + 28)) {
            Some(Resolved::Table(t)) => assert_eq!(t, &vec![CODE + 32, CODE + 44]),
            other => panic!("br x9 not resolved to the table: {:?}", other.is_some()),
        }
    }

    #[test]
    fn table_base_jumped_over_to_the_dispatch_and_a_call_that_never_returns() {
        // neohtop: the base is set and the code jumps to the dispatch; the code in between (in address order) is
        // entered from elsewhere and ends in a call to a panic wrapper that never returns.
        //   0: cbz x0, 4  1: adrp x1  2: add x1, x1, #0x100  3: b 6  4: bl 12  5: nop (case 0)
        //   6: ldrb w4, [x1, x2]  7: adr x3, 5  8: add x3, x3, x4, lsl #2  9: br x3  10: ret  11: ret  12: udf (panic)
        const NOP: u32 = 0xd503_201f;
        let code = [cbz_x0(4), 0x9000_0021, 0x9104_0021, b(3), 0x9400_0008, NOP, 0x3862_6824, 0x10ff_ffc3, 0x8b04_0863, 0xd61f_0060, RET, RET, 0];
        let p = with_table(&code, &[CODE, CODE + 48], &[0, 1]);
        match p.resolved.get(&(CODE + 36)) {
            Some(Resolved::Table(t)) => assert_eq!(t, &vec![CODE + 20, CODE + 24]),
            other => panic!("br x3 not resolved: {:?}", other.is_some()),
        }
    }

    #[test]
    fn table_target_kept_across_a_call_to_an_outlined_helper() {
        // Chiri: the target is computed, then `bl OUTLINED_FUNCTION` (it writes w24 only), then `br x12`.
        //   0: adrp x11  1: add x11, x11, #0x100  2: adr x12, 2  3: ldrsw x13, [x11, x10, lsl #2]  4: add x12, x12, x13
        //   5: bl 9  6: br x12  7: ret  8: ret      9: mov w24, #1  10: ret
        let code = [0x9000_002b, 0x9104_016b, 0x1000_000c, 0xb8aa_796d, 0x8b0d_018c, 0x9400_0004, 0xd61f_0180, RET, RET, 0x5280_0038, RET];
        let mut table = vec![];
        for off in [20i32, 24] {
            table.extend(off.to_le_bytes());
        }
        let p = with_table(&code, &[CODE, CODE + 36], &table);
        match p.resolved.get(&(CODE + 24)) {
            Some(Resolved::Table(t)) => assert_eq!(t, &vec![CODE + 28, CODE + 32]),
            other => panic!("br x12 not resolved: {:?}", other.is_some()),
        }
    }

    #[test]
    fn unbounded_table_ends_where_the_code_forms_the_next_address() {
        // Chiri: the index is a u32 loaded after a call, with no bound; the byte table (base in x23, set before the
        // loop) lies right before another function's table. Read on into that one, a case went to code that writes x23
        // and jumps to the loop head, and the base was never known.
        //   A:  0: adrp x23  1: add x23, x23, #0x100  2: nop (loop head, case 0)  3: cbz x0, 10  4: bl 13
        //       5: ldr w8, [x0]  6: adr x9, 2  7: ldrb w10, [x23, x8]  8: add x9, x9, x10, lsl #2  9: br x9  10: ret
        //      11: ldr x23, [sp]  12: b 2
        //   B: 13: ret      C: 14: adrp x1  15: add x1, x1, #0x102 (the next table)  16: ret
        const NOP: u32 = 0xd503_201f;
        let code = [
            0x9000_0037, 0x9104_02f7, NOP, cbz_x0(7), 0x9400_0009, 0xb940_0008, 0x10ff_ff89, 0x3868_6aea, 0x8b0a_0929, 0xd61f_0120, RET,
            0xf940_03f7, b(-10), RET, 0x9000_0021, 0x9104_0821, RET,
        ];
        let p = with_table(&code, &[CODE, CODE + 52, CODE + 56], &[0, 1, 9]);
        match p.resolved.get(&(CODE + 36)) {
            Some(Resolved::Table(t)) => assert_eq!(t, &vec![CODE + 8, CODE + 12]),
            other => panic!("br x9 not resolved: {:?}", other.is_some()),
        }
    }

    #[test]
    fn table_base_parked_in_another_register_round_the_loop() {
        // Chiri and KeyEcho: the base is kept in a callee-saved register, parked in another one and restored in the
        // loop (`mov x21, x27; ldr x27, [sp]; mov x27, x21`); the index is masked (`and #1`: two entries, the third
        // byte of the table is something else).
        //   0: adrp x27  1: add x27, x27, #0x100  2: and x8, x8, #1  3: adr x9, 7  4: ldrb w10, [x27, x8]
        //   5: add x9, x9, x10, lsl #2  6: br x9  7: mov x21, x27  8: ldr x27, [sp]  9: mov x27, x21  10: cbnz x0, 2
        //   11: ret
        let code = [0x9000_003b, 0x9104_037b, 0x9240_0108, 0x1000_0089, 0x3868_6b6a, 0x8b0a_0929, 0xd61f_0120, 0xaa1b_03f5, 0xf940_03fb, 0xaa15_03fb, cbnz_x0(-8), RET];
        let p = with_table(&code, &[CODE], &[0, 4, 1]);
        match p.resolved.get(&(CODE + 24)) {
            Some(Resolved::Table(t)) => assert_eq!(t, &vec![CODE + 28, CODE + 44]),
            other => panic!("br x9 not resolved: {:?}", other.is_some()),
        }
    }

    #[test]
    fn instructions_of_the_cases_between_the_table_load_and_the_br() {
        // The same with three instructions between the sum and the `br` (clang -Oz moves what the cases have in common up
        // there). The load was looked for in the last four only, so the parked base was not followed; the table, listed as
        // a function start in the code, then got a jump written over its first entry.
        //   6: mov s15, v0.s[3]  7: mov s14, v0.s[1]  8: nop  9: br x9  10: mov x21, x27 ... 13: cbnz x0, 2  14: ret
        let code = [
            0x9000_003b, 0x9104_037b, 0x9240_0108, 0x1000_00e9, 0x3868_6b6a, 0x8b0a_0929, 0x5e1c_040f, 0x5e0c_040e, 0xd503_201f, 0xd61f_0120, 0xaa1b_03f5, 0xf940_03fb,
            0xaa15_03fb, cbnz_x0(-11), RET,
        ];
        let p = with_table(&code, &[CODE], &[0, 4, 1]);
        match p.resolved.get(&(CODE + 36)) {
            Some(Resolved::Table(t)) => assert_eq!(t, &vec![CODE + 40, CODE + 56]),
            other => panic!("br x9 not resolved: {:?}", other.is_some()),
        }
    }

    #[test]
    fn table_base_put_back_by_an_outlined_helper() {
        // A random program (-Oz): as in table_base_parked_in_another_register_round_the_loop, but the copy that puts the base back is in an outlined function.
        //   0..8: as there  9: bl 12  10: cbnz x0, 2  11: ret      12: mov x27, x21  13: ret
        let code = [
            0x9000_003b, 0x9104_037b, 0x9240_0108, 0x1000_0089, 0x3868_6b6a, 0x8b0a_0929, 0xd61f_0120, 0xaa1b_03f5, 0xf940_03fb, 0x9400_0003, cbnz_x0(-8), RET,
            0xaa15_03fb, RET,
        ];
        let p = with_table(&code, &[CODE, CODE + 48], &[0, 4, 1]);
        assert!(p.unresolved_tables().is_empty());
        match p.resolved.get(&(CODE + 24)) {
            Some(Resolved::Table(t)) => assert_eq!(t, &vec![CODE + 28, CODE + 44]),
            other => panic!("br x9 not resolved: {:?}", other.is_some()),
        }
    }

    #[test]
    fn a_saved_register_that_a_local_is_loaded_into_is_still_saved() {
        // The update helper (Rust, plist's reader): the loop keeps the table's base in x27 and calls a function that saves
        // x27, loads a local into it, writes it once more and puts it back. The load was taken for the end of saving, the
        // second write for one the caller sees.
        //    0: adrp x27, table  1: add x27, x27, #0x100  2: bl 11  3: and x8, x8, #1  4: adr x9, 8
        //    5: ldrb w10, [x27, x8]  6: add x9, x9, x10, lsl #2  7: br x9  8: b 2  9: ret  10: ret
        //   11: sub sp, sp, #32  12: stp x28, x27, [sp, #16]  13: cbz x0, 14  14: ldr x27, [sp, #8]  15: mov x27, x0
        //   16: ldp x28, x27, [sp, #16]  17: add sp, sp, #32  18: ret
        let code = |local: u32| {
            [
                0x9000_003b, 0x9104_037b, 0x9400_0009, 0x9240_0108, 0x1000_0089, 0x3868_6b6a, 0x8b0a_0929, 0xd61f_0120, b(-6), RET, RET, 0xd100_83ff, 0xa901_6ffc, cbz_x0(1),
                local, 0xaa00_03fb, 0xa941_6ffc, 0x9100_83ff, RET,
            ]
        };
        let p = with_table(&code(0xf940_07fb), &[CODE, CODE + 44], &[0, 1]);
        match p.resolved.get(&(CODE + 28)) {
            Some(Resolved::Table(t)) => assert_eq!(t, &vec![CODE + 32, CODE + 36]),
            other => panic!("br x9 not resolved: {:?}", other.is_some()),
        }
        // loaded from where it was saved (ldr x27, [sp, #24]) and written after that: the caller does see it
        assert_eq!(with_table(&code(0xf940_0ffb), &[CODE, CODE + 44], &[0, 1]).unresolved_tables(), vec![CODE + 28]);
    }

    #[test]
    fn a_table_that_is_not_followed_is_reported() {
        // As above, but the base comes back from memory: nobody knows the cases.   12: ldr x27, [sp]
        let code = [
            0x9000_003b, 0x9104_037b, 0x9240_0108, 0x1000_0089, 0x3868_6b6a, 0x8b0a_0929, 0xd61f_0120, 0xaa1b_03f5, 0xf940_03fb, 0x9400_0003, cbnz_x0(-8), RET,
            0xf940_03fb, RET,
        ];
        let p = with_table(&code, &[CODE, CODE + 48], &[0, 4, 1]);
        assert_eq!(p.unresolved_tables(), vec![CODE + 24]);
    }

    #[test]
    fn a_tail_call_through_a_register_leaves_the_function() {
        // A tail call to a callback (`ldp x29, x30, [sp], #16; br x6`) that the start reaches without passing a load
        // made before a loop: taken for a jump that may go anywhere in the function, it made the loaded register
        // unknown at the loop head. glide's toml on_scalar lost a table base that way (a case "is not a known function
        // start"); GitLight's hyper code loses the TLV thunk it keeps in x21 and calls in the loop (35 calls).
        //    0: stp x29, x30, [sp, #-16]!  1: mov x29, sp  2: cbz x0, 6  3: mov x0, x2  4: ldp x29, x30, [sp], #16
        //    5: br x6  6: adrp x21, GOT page  7: ldr x21, [x21, #0x10]  8: blr x21  9: cbnz x0, 8
        //   10: ldp x29, x30, [sp], #16  11: ret
        let code = [
            0xa9bf_7bfd,
            0x9100_03fd,
            cbz_x0(4),
            0xaa02_03e0,
            0xa8c1_7bfd,
            0xd61f_00c0,
            0x9000_0035,
            0xf940_0ab5,
            0xd63f_02a0,
            cbnz_x0(-1),
            0xa8c1_7bfd,
            RET,
        ];
        let p = Program::build(&image(&code));
        assert!(matches!(p.resolved.get(&(CODE + 32)), Some(Resolved::Import(0))), "blr x21 not resolved to the import");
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

    #[test]
    fn go_programs_get_resume_sites() {
        // only with __go_buildinfo: every call's return site in the same unit becomes a label of it
        //   0: bl 3  1: nop  2: ret  3: ret
        let code = [0x9400_0003, 0xd503_201f, RET, RET];
        let p = Program::build(&image(&code));
        assert!(!p.go && p.resume.is_empty());
        let mut m = image(&code);
        m.segs[1].sects.push(Sect {
            seg: "__DATA".into(),
            name: "__go_buildinfo".into(),
            addr: 0x1_0000_4100,
            size: 32,
            offset: 0x4100,
            align: 4,
            flags: 0,
            reserved1: 0,
            reserved2: 0,
            reserved3: 0,
        });
        let p = Program::build(&m);
        assert!(p.go);
        let u = p.unit_of[&CODE];
        assert_eq!(p.resume[u], vec![CODE, CODE + 4]);
        assert!(p.units[u].labels.contains(&(CODE + 4)));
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
    fn async_functions_pop_their_stack_arguments() {
        let pop = |code: &[u32]| {
            let m = image(code);
            let p = Program::build(&m);
            assert!(!p.returns_plainly(&m.imports, CODE));
            p.async_pop(&m.imports, CODE)
        };
        const MOV_X0_X7: u32 = 0xaa07_03e0;
        const MOV_X7_X0: u32 = 0xaa00_03e7;
        const LDR_X9_SP: u32 = 0xf940_03e9; // ldr x9, [sp]
        const LDR_X9_SP_28: u32 = 0xf940_17e9; // ldr x9, [sp, #0x28]
        const LDR_D0_SP_8: u32 = 0xfd40_07e0; // ldr d0, [sp, #8]
        const SUB_SP_20: u32 = 0xd100_83ff;
        const ADD_SP_20: u32 = 0x9100_83ff;
        assert_eq!(pop(&[BR_X0]), 8);
        // the eighth word is the second one on the x86 stack: two words and the padding
        assert_eq!(pop(&[MOV_X0_X7, BR_X0]), 24);
        // x7 written first is no argument
        assert_eq!(pop(&[MOV_X7_X0, MOV_X0_X7, BR_X0]), 8);
        // one arm stack word: x6, x7 and it
        assert_eq!(pop(&[LDR_X9_SP, BR_X0]), 24);
        // the second arm stack word, from inside a frame: four words and the padding
        assert_eq!(pop(&[SUB_SP_20, LDR_X9_SP_28, ADD_SP_20, BR_X0]), 40);
        // a local of the function's own frame is no argument
        assert_eq!(pop(&[SUB_SP_20, LDR_X9_SP, ADD_SP_20, BR_X0]), 8);
        // doubles spill without the integer registers being full
        assert_eq!(pop(&[LDR_D0_SP_8, BR_X0]), 24);
        // it popped 32 bytes of arm arguments that nothing read: at least three words
        assert_eq!(pop(&[ADD_SP_20, BR_X0]), 24);
    }

    #[test]
    fn async_pop_follows_sp_into_outlined_helpers() {
        // WallpaperAgent: the `sub sp` of a Swift async prologue sits in an outlined helper called with `bl`. Taken as
        // a plain call, sp stayed at the entry's, the frame record at [sp, #0x98] read as the 19th stack argument, and
        // aot_enter popped 184 bytes for a resume function the job loop had given 8: the loop returned into its stack.
        let pop = |code: &[u32]| {
            let m = image(code);
            let p = Program::build(&m);
            assert!(!p.returns_plainly(&m.imports, CODE));
            p.async_pop(&m.imports, CODE)
        };
        const SUB_SP_A0: u32 = 0xd102_83ff;
        const ADD_SP_A0: u32 = 0x9102_83ff;
        const ADD_X29_SP_90: u32 = 0x9102_43fd;
        const LDR_X9_SP_98: u32 = 0xf940_4fe9;
        const RET: u32 = 0xd65f_03c0;
        const B_NEXT: u32 = 0x1400_0001;
        let bl = |n: u32| 0x9400_0000 | n;
        // bl prologue helper; add x29, sp, #0x90; ldr x9, [sp, #0x98]; bl epilogue helper; br x0
        assert_eq!(pop(&[bl(5), ADD_X29_SP_90, LDR_X9_SP_98, bl(4), BR_X0, SUB_SP_A0, RET, ADD_SP_A0, RET]), 8);
        // a helper that is not straight code is taken as a plain call, but a frame pointer above the entry's sp shows
        // that sp was lost, so the load proves nothing
        assert_eq!(pop(&[bl(4), ADD_X29_SP_90, LDR_X9_SP_98, BR_X0, SUB_SP_A0, B_NEXT, RET]), 8);
        // still found: an argument read before the helper ran
        assert_eq!(pop(&[0xf940_03e9, bl(4), ADD_X29_SP_90, BR_X0, SUB_SP_A0, RET]), 24);
    }

    #[test]
    fn loop_head_is_a_join() {
        // 0: adrp  1: ldr  2: blr x8 (loop head, also reached from the cbnz below)  3: cbnz x0, 2  4: ret
        let code = [ADRP_X8_GOT, LDR_X8_SLOT, BLR_X8, cbnz_x0(-1), RET];
        assert_eq!(resolved(&code), Vec::<usize>::new());
    }
}
