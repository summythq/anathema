//! What the code around a call says about the callee's signature, for imports no table knows.
//!
//! The generic bridge passes x0..x7 and the arm stack on as they are. Two shapes need more, and both show at the call:
//!  - a `va_list`. On arm64 macOS it is a plain pointer to the caller's own variadic arguments, so its first value is the
//!    stack pointer at function entry. x86_64 wants a struct. (rapportd: CoreUtils' NSErrorV)
//!  - a result returned in memory. arm64 passes its address in x8, which is otherwise a scratch register that dies at a
//!    call: a value put there that nothing but the call can use is that address. x86_64 C and C++ take it as a hidden
//!    first argument. (icdd: LaunchServices' _LSGetVersionFromString)

use crate::cfg::{writes, Program, Resolved, Unit};
use crate::decode::{Addr, Insn, LogOp, Mode, SP, ZR};
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// General registers an instruction reads, SP (32) included.
pub fn reads(word: u32, ins: &Insn, out: &mut Vec<u8>) {
    use Insn::*;
    let mem = |rn: u8, addr: Addr| match addr {
        Addr::Lit { .. } => vec![],
        Addr::Reg { rm, .. } => vec![rn, rm],
        Addr::Imm { .. } => vec![rn],
    };
    match *ins {
        AddSubImm { rn, .. } | LogImm { rn, .. } | Clz { rn, .. } | Cls { rn, .. } | Rbit { rn, .. } | Rev { rn, .. } => out.push(rn),
        // the fields of rd a BFM leaves alone
        Bfm { op, rd, rn, .. } => out.extend(if op == 1 { vec![rd, rn] } else { vec![rn] }),
        MovW { kind: 3, rd, .. } => out.push(rd),
        AddSubSh { rn, rm, .. } | AddSubExt { rn, rm, .. } | AddSubC { rn, rm, .. } | LogSh { rn, rm, .. } | Extr { rn, rm, .. } => out.extend([rn, rm]),
        ShV { rn, rm, .. } | Mulh { rn, rm, .. } | Div { rn, rm, .. } | Csel { rn, rm, .. } | Crc { rn, rm, .. } => out.extend([rn, rm]),
        Madd { rn, rm, ra, .. } | Mull { rn, rm, ra, .. } => out.extend([rn, rm, ra]),
        Ccmp { imm, rn, rm, .. } => out.extend(if imm { vec![rn] } else { vec![rn, rm] }),
        Ld { rn, addr, .. } | VLd { rn, addr, .. } | VSt { rn, addr, .. } => out.extend(mem(rn, addr)),
        St { rt, rn, addr, .. } => {
            out.push(rt);
            out.extend(mem(rn, addr))
        }
        Ldp { rn, .. } | VLdp { rn, .. } | VStp { rn, .. } | Ldex { rn, .. } | Ldar { rn, .. } => out.push(rn),
        Stp { rt, rt2, rn, .. } => out.extend([rt, rt2, rn]),
        Stex { rt, rt2, rn, .. } => out.extend([rt, rt2, rn]),
        Stlr { rt, rn, .. } => out.extend([rt, rn]),
        Atomic { rs, rn, .. } => out.extend([rs, rn]),
        Cas { rs, rt, rn, .. } => out.extend([rs, rt, rn]),
        Casp { rs, rt, rn, .. } => out.extend([rs, rs + 1, rt, rt + 1, rn]),
        LdLane { rn, wb, .. } | LdMul { rn, wb, .. } | LdRep { rn, wb, .. } => {
            out.push(rn);
            out.extend(wb)
        }
        Cbz { rt, .. } | Tbz { rt, .. } | Msr { rt, .. } | Sys { l: false, rt, .. } => out.push(rt),
        Br { rn } | Blr { rn } | Ret { rn } => out.push(rn),
        FmovFromG { rn, .. } | CvtIF { rn, .. } | VDupG { rn, .. } | InsG { rn, .. } => out.push(rn),
        // PACIA and friends: the pointer and the modifier. The hint forms (pacibsp) name no register.
        Pac { .. } if word >> 16 == 0xdac1 => out.extend([(word & 31) as u8, (word >> 5 & 31) as u8]),
        Unsup(_) => out.extend(0..31),
        _ => {}
    }
    out.retain(|&r| r != ZR);
}

#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub struct Hint {
    /// this argument register holds the start of the caller's variadic arguments
    pub va_list: Option<u8>,
    /// x8 holds the address the result goes to
    pub sret: bool,
}

/// `_NSErrorV`, `_vlog`, `_xpc_create_with_format_and_arguments`: a name that goes with a va_list. A function may hand out
/// the address of a named argument it got on the stack as well, so the caller alone is not enough.
pub fn named_for_va_list(name: &str) -> bool {
    let n = name.trim_start_matches('_');
    let low = n.to_ascii_lowercase();
    n.ends_with('V')
        || n.contains("V_")
        || n.contains("VA")
        || ["vlog", "vsyslog", "vprint", "vsprint", "vsnprint", "vfprint", "vasprint", "vscan", "logv", "valist", "va_list", "arguments"].iter().any(|k| low.contains(k))
}

/// Call instruction (or tail jump) to an import -> what its caller shows. `takes_x8`: imports that read x8 as an ordinary
/// argument (`objc_release_x8`).
pub fn scan(p: &Program, takes_x8: &dyn Fn(usize) -> bool) -> HashMap<u64, Hint> {
    let mut out: HashMap<u64, Hint> = HashMap::new();
    let sites = sret_sites(p, takes_x8);
    // An import returns its result in memory at every call or none: one call that shows it makes them all struct-return
    // calls, whatever the others do with x8 before (libbotan: get_future after `add x8, sp` once, after a reload
    // twice, where x86 get_future wrote its future to the wrong place: "Argon2 error: ... no associated state").
    let shown: BTreeSet<usize> = sites.iter().filter_map(|&a| callee(p, a)).collect();
    for pc in sites {
        out.entry(pc).or_default().sret = true;
    }
    for &a in p.insns.keys() {
        if let Some(i) = callee(p, a).filter(|i| shown.contains(i)) {
            if matches!(p.insns[&a].1, Insn::Bl { .. } | Insn::Blr { .. } | Insn::B { .. }) && !takes_x8(i) {
                out.entry(a).or_default().sret = true;
            }
        }
    }
    for u in &p.units {
        for (pc, r) in va_list_sites(p, u) {
            out.entry(pc).or_default().va_list = Some(r);
        }
    }
    // A wrapper that returns the callee's result passes its own x8 on in a tail call and never touches it. The callee's
    // other callers tell, when there are any and they all agree.
    let mut votes: HashMap<usize, bool> = HashMap::new();
    let mut tails: Vec<(u64, usize)> = vec![];
    for (&a, (_, ins)) in &p.insns {
        if let Some(i) = callee(p, a) {
            match ins {
                Insn::Bl { .. } | Insn::Blr { .. } => *votes.entry(i).or_insert(true) &= out.get(&a).is_some_and(|h| h.sret),
                Insn::B { .. } => tails.push((a, i)),
                _ => {}
            }
        }
    }
    for (a, i) in tails {
        if votes.get(&i) == Some(&true) {
            out.entry(a).or_default().sret = true;
        }
    }
    out
}

/// M27AOT_SRET_LOG: why each call site got the struct-return hint, as (call address, import, reason), sorted.
pub fn sret_reasons(p: &Program, takes_x8: &dyn Fn(usize) -> bool) -> Vec<(u64, usize, String)> {
    let mut why = Some(vec![]);
    let sites = sret_sites_why(p, takes_x8, &mut why);
    let mut out: Vec<(u64, usize, String)> = why.unwrap().into_iter().filter_map(|(a, r)| callee(p, a).map(|i| (a, i, r))).collect();
    let direct: BTreeSet<u64> = sites.iter().copied().collect();
    let hints = scan(p, takes_x8);
    for (&a, h) in &hints {
        if h.sret && !direct.contains(&a) {
            if let Some(i) = callee(p, a) {
                let r = if matches!(p.insns[&a].1, Insn::B { .. }) { "a tail call whose import's other calls all have the hint" } else { "another call of the same import has the hint (consensus)" };
                out.push((a, i, r.to_string()));
            }
        }
    }
    out.sort();
    out.dedup_by(|x, y| x.0 == y.0);
    out
}

/// The import the instruction at `a` calls or jumps to.
pub fn callee(p: &Program, a: u64) -> Option<usize> {
    match p.insns.get(&a)?.1 {
        Insn::Bl { off } | Insn::B { off } => p.stub_import((a as i64 + off) as u64),
        Insn::Blr { .. } | Insn::Br { .. } => match p.resolved.get(&a) {
            Some(Resolved::Import(i)) => Some(*i),
            _ => None,
        },
        _ => None,
    }
}

/// Calls to imports that some value of x8 reaches which nothing else reads on any path. A local function that gets such
/// a value may pass it on without touching it, so its entry counts as one more place that sets x8, but only once every
/// direct call of it does: its bridges serve all its callers, and a function that some caller calls with x8 dead
/// (KeyEcho's 0x10021dcf4, a Rust allocation helper with 30 callers, one reached by a dead stack address) does not take
/// x8 at all. Its first import calls (malloc) then went through the struct-return bridge, which handed malloc x8.
fn sret_sites(p: &Program, takes_x8: &dyn Fn(usize) -> bool) -> Vec<u64> {
    sret_sites_why(p, takes_x8, &mut None)
}

/// sret_sites, and with `why` each site's reason: the x8 definition (or the local function entry it was passed into)
/// and whether the way went past an outlined helper that keeps x8
fn sret_sites_why(p: &Program, takes_x8: &dyn Fn(usize) -> bool, why: &mut Option<Vec<(u64, String)>>) -> Vec<u64> {
    let mut out = vec![];
    let mut entries: BTreeSet<u64> = BTreeSet::new();
    let mut from: Vec<u64> = vec![];
    // the direct calls (bl, b) of each local function
    let mut callers: HashMap<u64, usize> = HashMap::new();
    for (&a, (_, ins)) in &p.insns {
        let kept = |r: u8| (19..=28).contains(&r);
        // an address in the frame, or one kept over calls. Loads stay out: a loaded x8 that nothing reads can be a dead
        // load (Finder, before strlen and objc_release), even one from the frame (UniversalControl's call of
        // CFPasteboardGetDataFlags, which returns a scalar). A call that passes a reloaded result address on is covered
        // when another call of the same import shows it (scan).
        let addr = match *ins {
            Insn::AddSubImm { sf: true, set: false, rd: 8, rn, .. } => rn == SP || rn == 29 || kept(rn),
            Insn::LogSh { sf: true, op: LogOp::Orr, inv: false, rd: 8, rn: ZR, rm, amt: 0, .. } => kept(rm),
            _ => false,
        };
        if addr {
            from.push(a + 4);
        }
        if let Insn::Bl { off } | Insn::B { off } = *ins {
            let t = (a as i64 + off) as u64;
            if p.entry_of.contains_key(&t) && p.stub_import(t).is_none() {
                *callers.entry(t).or_default() += 1;
            }
        }
    }
    let mut passing: HashMap<u64, BTreeSet<u64>> = HashMap::new();
    while let Some(start) = from.pop() {
        for (a, via) in x8_dies_at_via(p, start, true).unwrap_or_default() {
            match callee(p, a) {
                Some(i) if takes_x8(i) => {}
                Some(_) => {
                    out.push(a);
                    if let Some(w) = why.as_mut() {
                        let from = if entries.contains(&start) { format!("x8 passed into the local function {start:#x}") } else { format!("x8 set at {:#x}", start - 4) };
                        w.push((a, format!("{from}{}", if via { ", past an outlined helper that keeps x8" } else { "" })));
                    }
                }
                None => {
                    if let Insn::Bl { off } | Insn::B { off } = p.insns[&a].1 {
                        let t = (a as i64 + off) as u64;
                        if !p.entry_of.contains_key(&t) {
                            continue;
                        }
                        let ps = passing.entry(t).or_default();
                        ps.insert(a);
                        if ps.len() >= callers.get(&t).copied().unwrap_or(0) && entries.insert(t) {
                            from.push(t);
                        }
                    }
                }
            }
        }
    }
    out.sort_unstable();
    out.dedup();
    out
}

#[derive(PartialEq)]
enum X8 {
    Reads,
    Keeps,
    Ends,
}

/// What the local function at `t` does with x8. Outlined helpers do not follow the calling convention: one may read
/// x8 as it is (KeyEcho's `cmp x8, x10`), or leave it alone, so that it lives on past the `bl`.
fn callee_x8(p: &Program, t: u64) -> X8 {
    let Some(unit) = p.unit_of.get(&t) else { return X8::Ends };
    let (mut work, mut seen, mut keeps) = (vec![t], BTreeSet::new(), true);
    while let Some(a) = work.pop() {
        if p.unit_of.get(&a) != Some(unit) || !seen.insert(a) {
            continue;
        }
        if seen.len() > 64 {
            return X8::Ends;
        }
        let (word, ins) = &p.insns[&a];
        let mut r = vec![];
        reads(*word, ins, &mut r);
        if r.contains(&8) {
            return X8::Reads;
        }
        match *ins {
            Insn::Ret { .. } => continue,
            Insn::Bl { .. } | Insn::Blr { .. } | Insn::Br { .. } | Insn::Eret | Insn::Exc { .. } => {
                keeps = false;
                continue;
            }
            Insn::B { off } => {
                let n = (a as i64 + off) as u64;
                if p.unit_of.get(&n) == Some(unit) && !p.entry_of.contains_key(&n) {
                    work.push(n);
                } else {
                    keeps = false;
                }
                continue;
            }
            Insn::Bcond { off, .. } | Insn::Cbz { off, .. } | Insn::Tbz { off, .. } => work.push((a as i64 + off) as u64),
            _ => {}
        }
        let mut w = vec![];
        writes(ins, &mut w);
        if w.contains(&8) {
            keeps = false;
        } else {
            work.push(a + 4);
        }
    }
    if keeps { X8::Keeps } else { X8::Ends }
}

/// The calls that the value of x8 at `start` reaches, unless something reads it first, a local callee included (`look`).
fn x8_dies_at(p: &Program, start: u64, look: bool) -> Option<Vec<u64>> {
    x8_dies_at_via(p, start, look).map(|v| v.into_iter().map(|(a, _)| a).collect())
}

/// x8_dies_at, each call with whether the way there went past an outlined helper that keeps x8 (for M27AOT_SRET_LOG)
fn x8_dies_at_via(p: &Program, start: u64, look: bool) -> Option<Vec<(u64, bool)>> {
    let local = |t: u64| if look && p.stub_import(t).is_none() && p.insns.contains_key(&t) { callee_x8(p, t) } else { X8::Ends };
    let unit = p.unit_of.get(&start)?;
    let (mut work, mut seen, mut calls) = (vec![(start, false)], BTreeSet::new(), vec![]);
    while let Some((a, via)) = work.pop() {
        if p.unit_of.get(&a) != Some(unit) || !seen.insert(a) {
            continue;
        }
        if seen.len() > 400 {
            return None;
        }
        let (word, ins) = &p.insns[&a];
        let mut r = vec![];
        reads(*word, ins, &mut r);
        if r.contains(&8) {
            return None;
        }
        match *ins {
            Insn::Bl { off } => {
                match local((a as i64 + off) as u64) {
                    X8::Reads => return None,
                    X8::Keeps => work.push((a + 4, true)),
                    X8::Ends => calls.push((a, via)),
                }
                continue;
            }
            Insn::Blr { .. } => {
                calls.push((a, via));
                continue;
            }
            Insn::B { off } => {
                let t = (a as i64 + off) as u64;
                if p.unit_of.get(&t) == Some(unit) && !p.entry_of.contains_key(&t) {
                    work.push((t, via));
                } else if local(t) == X8::Reads {
                    return None;
                } else {
                    calls.push((a, via)); // a tail call
                }
                continue;
            }
            Insn::Br { .. } => {
                match p.resolved.get(&a) {
                    Some(Resolved::Table(ts)) => work.extend(ts.iter().map(|&t| (t, via))),
                    _ => calls.push((a, via)),
                }
                continue;
            }
            Insn::Bcond { off, .. } | Insn::Cbz { off, .. } | Insn::Tbz { off, .. } => work.push(((a as i64 + off) as u64, via)),
            Insn::Ret { .. } | Insn::Eret | Insn::Exc { .. } => continue,
            _ => {}
        }
        let mut w = vec![];
        writes(ins, &mut w);
        if !w.contains(&8) {
            work.push((a + 4, via));
        }
    }
    Some(calls)
}

/// Known values: distances from the stack pointer at function entry, in registers (SP last) and stack slots.
#[derive(Clone, PartialEq)]
struct Frame {
    r: [Option<i64>; 33],
    slots: BTreeMap<i64, i64>,
    /// the lowest frame address handed to a callee or stored: calls may change the slots from there up. (Only the
    /// lowest one is ever used; keeping them all made the analysis clone, compare and merge sets at every branch:
    /// 645 s and 12 GB on an 821k-instruction app.)
    out: Option<i64>,
}

impl Frame {
    fn meet(&mut self, o: &Frame) {
        for k in 0..33 {
            if self.r[k] != o.r[k] {
                self.r[k] = None;
            }
        }
        self.slots.retain(|k, v| o.slots.get(k) == Some(v));
        self.hand_out(o.out);
    }
    fn hand_out(&mut self, vs: impl IntoIterator<Item = i64>) {
        for v in vs {
            self.out = Some(self.out.map_or(v, |o| o.min(v)));
        }
    }
}

/// Calls to imports with an argument register that holds the stack pointer of the caller's entry: the address of the
/// first variadic argument (or of the first named one on the stack; a function with those rarely takes its address).
fn va_list_sites(p: &Program, u: &Unit) -> Vec<(u64, u8)> {
    // only units that could form that address: something is added to the frame or stack pointer
    let forms = |a: &u64| matches!(p.insns[a].1, Insn::AddSubImm { sf: true, sub: false, set: false, rd, rn, .. } if rn == SP || rn == 29 && rd != SP);
    if !u.addrs.iter().any(forms) {
        return vec![];
    }
    let mut at: HashMap<u64, Frame> = HashMap::new();
    for &e in &u.entries {
        let mut f = Frame { r: [None; 33], slots: BTreeMap::new(), out: None };
        f.r[SP as usize] = Some(0);
        at.insert(e, f);
    }
    let mut out: BTreeMap<u64, u8> = BTreeMap::new();
    let mut work: Vec<u64> = u.entries.clone();
    let mut steps = 0usize;
    while let Some(b) = work.pop() {
        let mut f = at[&b].clone();
        let mut a = b;
        loop {
            steps += 1;
            if p.unit_of.get(&a) != Some(&u.id) || steps > 40 * u.addrs.len() + 1000 {
                break;
            }
            let ins = &p.insns[&a].1;
            let mut to: Vec<u64> = vec![];
            let mut falls = true;
            match *ins {
                Insn::Bl { .. } | Insn::Blr { .. } => {
                    // set again below when a later state of this block no longer knows it
                    out.remove(&a);
                    if callee(p, a).is_some() {
                        if let Some(k) = (0..8).find(|&k| f.r[k] == Some(0)) {
                            out.insert(a, k as u8);
                        }
                    }
                    let args: Vec<i64> = f.r[..9].iter().flatten().copied().collect();
                    f.hand_out(args);
                    f.r[..19].fill(None);
                    f.r[30] = None;
                    if let Some(lo) = f.out {
                        f.slots.retain(|&s, _| s < lo); // the callee may have moved a va_list on
                    }
                }
                Insn::B { off } => {
                    to.push((a as i64 + off) as u64);
                    falls = false;
                }
                Insn::Bcond { off, .. } | Insn::Cbz { off, .. } | Insn::Tbz { off, .. } => to.push((a as i64 + off) as u64),
                Insn::Br { .. } => {
                    if let Some(Resolved::Table(ts)) = p.resolved.get(&a) {
                        to.extend(ts);
                    }
                    falls = false;
                }
                Insn::Ret { .. } | Insn::Eret => falls = false,
                _ => step(ins, &mut f),
            }
            let ends = falls && u.labels.contains(&(a + 4));
            if ends {
                to.push(a + 4);
            }
            for t in to {
                if p.unit_of.get(&t) != Some(&u.id) {
                    continue;
                }
                match at.get_mut(&t) {
                    None => {
                        at.insert(t, f.clone());
                        work.push(t);
                    }
                    Some(old) => {
                        let mut new = old.clone();
                        new.meet(&f);
                        if new != *old {
                            *old = new;
                            work.push(t);
                        }
                    }
                }
            }
            if !falls || ends {
                break;
            }
            a += 4;
        }
    }
    out.into_iter().collect()
}

fn step(ins: &Insn, f: &mut Frame) {
    let get = |f: &Frame, r: u8| if r == ZR { None } else { f.r[r as usize] };
    let base = |f: &Frame, rn: u8, off: i64, mode: Mode| get(f, rn).map(|b| if mode == Mode::Post { b } else { b + off });
    // the base register after a pre- or post-indexed access
    let wb = |f: &Frame, rn: u8, off: i64, mode: Mode| (mode != Mode::Offset).then(|| (rn, get(f, rn).map(|b| b + off)));
    let mut set: Vec<(u8, Option<i64>)> = vec![];
    match *ins {
        Insn::AddSubImm { sf: true, sub, set: false, rd, rn, imm } => {
            set.push((rd, get(f, rn).map(|b| if sub { b - imm as i64 } else { b + imm as i64 })))
        }
        Insn::LogSh { sf: true, op: LogOp::Orr, inv: false, rd, rn: ZR, rm, amt: 0, .. } => set.push((rd, get(f, rm))),
        Insn::St { size: 3, rt, rn, addr: Addr::Imm { off, mode } } => {
            if let Some(s) = base(f, rn, off, mode) {
                let v = get(f, rt);
                f.hand_out(v);
                match get(f, rt) {
                    Some(v) => f.slots.insert(s, v),
                    None => f.slots.remove(&s),
                };
            }
            set.extend(wb(f, rn, off, mode));
        }
        Insn::Stp { sz: 3, rt, rt2, rn, off, mode } => {
            if let Some(s) = base(f, rn, off, mode) {
                for (k, r) in [(0, rt), (8, rt2)] {
                    let v = get(f, r);
                    f.hand_out(v);
                    match get(f, r) {
                        Some(v) => f.slots.insert(s + k, v),
                        None => f.slots.remove(&(s + k)),
                    };
                }
            }
            set.extend(wb(f, rn, off, mode));
        }
        Insn::Ld { size: 3, rt, rn, addr: Addr::Imm { off, mode }, .. } => {
            let v = base(f, rn, off, mode).and_then(|s| f.slots.get(&s).copied());
            set.extend(wb(f, rn, off, mode));
            set.push((rt, v));
        }
        Insn::Ldp { sz: 3, rt, rt2, rn, off, mode, .. } => {
            let s = base(f, rn, off, mode);
            let v = |k: i64| s.and_then(|s| f.slots.get(&(s + k)).copied());
            let (a, b) = (v(0), v(8));
            set.extend(wb(f, rn, off, mode));
            set.extend([(rt, a), (rt2, b)]);
        }
        Insn::VStp { rn, off, mode, .. } | Insn::VLdp { rn, off, mode, .. } => set.extend(wb(f, rn, off, mode)),
        Insn::VSt { rn, addr: Addr::Imm { off, mode }, .. } | Insn::VLd { rn, addr: Addr::Imm { off, mode }, .. } => set.extend(wb(f, rn, off, mode)),
        _ => {}
    }
    let mut w = vec![];
    writes(ins, &mut w);
    for r in w {
        if r != ZR {
            f.r[r as usize] = None;
        }
    }
    for (r, v) in set {
        if r != ZR {
            f.r[r as usize] = v;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cfg::tests::image;

    const CODE: u64 = 0x1_0000_0100;
    // the call: x9 = the GOT slot image() binds to import 0
    const ADRP_X9: u32 = 0x9000_0029;
    const LDR_X9: u32 = 0xf940_0929;
    const BLR_X9: u32 = 0xd63f_0120;
    const BR_X9: u32 = 0xd61f_0120;
    const RET: u32 = 0xd65f_03c0;
    const PROLOGUE: [u32; 3] = [0xd100_83ff, 0xa901_7bfd, 0x9100_43fd]; // sub sp, #32; stp x29, x30, [sp, #16]; add x29, sp, #16
    const ADD_X3_X29_16: u32 = 0x9100_43a3;
    const ADD_X2_X29_24: u32 = 0x9100_63a2;
    const STR_X3_SP8: u32 = 0xf900_07e3;
    const LDR_X2_SP8: u32 = 0xf940_07e2;
    const ADD_X8_SP8: u32 = 0x9100_23e8;
    const MOV_X8_X19: u32 = 0xaa13_03e8;
    const LDR_X1_X8: u32 = 0xf940_0101;

    /// instruction index -> hint, for a function made of `parts`
    fn hints(parts: &[&[u32]]) -> Vec<(u64, Hint)> {
        let m = image(&parts.concat());
        let p = Program::build(&m);
        let mut v: Vec<_> = scan(&p, &|_| false).into_iter().map(|(a, h)| ((a - CODE) / 4, h)).collect();
        v.sort_by_key(|x| x.0);
        v
    }
    fn va(k: u8) -> Hint {
        Hint { va_list: Some(k), sret: false }
    }
    const SRET: Hint = Hint { va_list: None, sret: true };

    #[test]
    fn va_list_is_the_stack_pointer_at_entry() {
        assert_eq!(hints(&[&PROLOGUE, &[ADD_X3_X29_16, ADRP_X9, LDR_X9, BLR_X9, RET]]), vec![(6, va(3))]);
        // the second variadic argument is not where a va_list starts
        assert_eq!(hints(&[&PROLOGUE, &[ADD_X2_X29_24, ADRP_X9, LDR_X9, BLR_X9, RET]]), vec![]);
        // kept in the frame over another call
        let calls = [ADD_X3_X29_16, STR_X3_SP8, 0xd280_0003, ADRP_X9, LDR_X9, BLR_X9, LDR_X2_SP8, ADRP_X9, LDR_X9, BLR_X9, RET];
        assert_eq!(hints(&[&PROLOGUE, &calls]), vec![(12, va(2))]);
    }

    #[test]
    fn x8_that_only_the_call_can_use() {
        assert_eq!(hints(&[&PROLOGUE, &[ADD_X8_SP8, ADRP_X9, LDR_X9, BLR_X9, RET]]), vec![(6, SRET)]);
        assert_eq!(hints(&[&PROLOGUE, &[MOV_X8_X19, ADRP_X9, LDR_X9, BLR_X9, RET]]), vec![(6, SRET)]);
        // read before the call
        assert_eq!(hints(&[&PROLOGUE, &[ADD_X8_SP8, LDR_X1_X8, ADRP_X9, LDR_X9, BLR_X9, RET]]), vec![]);
        // read on the path that skips the call: cbz x0, the ldr
        let cbz = 0xb400_00a0;
        assert_eq!(hints(&[&PROLOGUE, &[ADD_X8_SP8, cbz, ADRP_X9, LDR_X9, BLR_X9, RET, LDR_X1_X8, RET]]), vec![]);
        // set before a branch, the call after it
        assert_eq!(hints(&[&PROLOGUE, &[ADD_X8_SP8, cbz, ADRP_X9, LDR_X9, BLR_X9, RET, 0xd280_0008, RET]]), vec![(7, SRET)]);
        // the other path hands x8 to a local helper that reads it (an outlined `cmp x8, x10`): not an address
        let (cbz4, bl7, cmp_x8_x10) = (0xb400_0080, 0x9400_0007, 0xeb0a_011f);
        let code = [ADD_X8_SP8, cbz4, bl7, RET, RET, ADRP_X9, LDR_X9, BLR_X9, RET, cmp_x8_x10, RET];
        assert_eq!(hints(&[&PROLOGUE, &code]), vec![]);
        // a helper that leaves x8 alone keeps it alive past the bl, and what follows reads it (KeyEcho before linkat)
        let code = [ADD_X8_SP8, cbz4, bl7, cmp_x8_x10, RET, ADRP_X9, LDR_X9, BLR_X9, RET, RET, RET];
        assert_eq!(hints(&[&PROLOGUE, &code]), vec![]);
        // a helper that writes x8 ends it like any call
        let mov_x8_0 = 0xd280_0008;
        let code = [ADD_X8_SP8, cbz4, bl7, cmp_x8_x10, RET, ADRP_X9, LDR_X9, BLR_X9, RET, mov_x8_0, RET];
        assert_eq!(hints(&[&PROLOGUE, &code]), vec![(10, SRET)]);

    }

    #[test]
    fn every_call_of_an_import_shown_to_return_in_memory() {
        // libbotan: promise<void>::get_future after `add x8, sp, #8` once, and after a reload of the function's own
        // result address (or with x8 not touched at all) elsewhere: all three calls return through x8
        let (ldr_x8_sp16, ldr_x8_x19) = (0xf940_0be8, 0xf940_0a68);
        // a load alone is not taken as an address, from the frame or from anywhere else
        assert_eq!(hints(&[&PROLOGUE, &[ldr_x8_sp16, ADRP_X9, LDR_X9, BLR_X9, RET]]), vec![]);
        assert_eq!(hints(&[&PROLOGUE, &[ldr_x8_x19, ADRP_X9, LDR_X9, BLR_X9, RET]]), vec![]);
        // one call shows it, the other call of the same import follows
        let code = [ldr_x8_sp16, ADRP_X9, LDR_X9, BLR_X9, ADD_X8_SP8, ADRP_X9, LDR_X9, BLR_X9, RET];
        assert_eq!(hints(&[&PROLOGUE, &code]), vec![(6, SRET), (10, SRET)]);
    }

    #[test]
    fn x8_passed_on_by_a_local_function() {
        // main: x8 = a buffer, bl f.  f: calls the import without touching x8
        let bl = 0x9400_0002;
        assert_eq!(hints(&[&PROLOGUE, &[ADD_X8_SP8, bl, RET, ADRP_X9, LDR_X9, BLR_X9, RET]]), vec![(8, SRET)]);
        // a stub is the import itself
        assert_eq!(hints(&[&PROLOGUE, &[ADD_X8_SP8, bl, RET, ADRP_X9, LDR_X9, BR_X9]]), vec![(4, SRET)]);
        // f has another caller that leaves x8 alone: f does not take it (KeyEcho: malloc got x8 for its size)
        let (bl3, bl2) = (0x9400_0003, 0x9400_0002);
        assert_eq!(hints(&[&PROLOGUE, &[ADD_X8_SP8, bl3, bl2, RET, ADRP_X9, LDR_X9, BLR_X9, RET]]), vec![]);
        // both callers pass a buffer
        assert_eq!(hints(&[&PROLOGUE, &[ADD_X8_SP8, 0x9400_0004, ADD_X8_SP8, bl, RET, ADRP_X9, LDR_X9, BLR_X9, RET]]), vec![(10, SRET)]);
    }

    #[test]
    fn names() {
        for n in ["_NSErrorV", "_NSErrorV_safe", "__ISDVLog", "_xpc_create_with_format_and_arguments", "_vsyslog"] {
            assert!(named_for_va_list(n), "{n}");
        }
        for n in ["_memcpy", "__Block_copy", "_swift_dynamicCast", "_CFNumberCreate", "_swift_endAccess"] {
            assert!(!named_for_va_list(n), "{n}");
        }
    }
}
