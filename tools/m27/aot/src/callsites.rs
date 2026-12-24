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

/// The last instruction of the function at `f` if that is a piece of code the compiler moved out of its callers (-Osize:
/// OUTLINED_FUNCTION_n): a few instructions in a row that leave sp alone and return. They run as if they stood in the caller.
fn outlined(p: &Program, f: u64) -> Option<u64> {
    for a in (f..f + 4 * 32).step_by(4) {
        let (_, ins) = p.insns.get(&a)?;
        match ins {
            Insn::Ret { .. } => return Some(a),
            _ => {
                let mut w = vec![];
                writes(ins, &mut w);
                if ins.is_term() || w.contains(&SP) || w.contains(&30) {
                    return None;
                }
            }
        }
    }
    None
}

/// The instructions that ran right before `call`, the nearest first, at most `max`: back to the last call or jump, but with
/// outlined ones in place of the call to them (modelmanagerd stores most arguments of AppleIntelligenceInferenceEvent.init
/// that way).
fn before(p: &Program, call: u64, max: usize) -> Vec<u64> {
    let mut out = vec![];
    let mut a = call;
    while out.len() < max {
        a -= 4;
        match p.insns.get(&a) {
            Some((_, Insn::Bl { off })) => {
                let f = (a as i64 + off) as u64;
                let Some(ret) = outlined(p, f) else { break };
                out.extend((0..(ret - f) / 4).rev().map(|k| f + 4 * k));
            }
            None | Some((_, Insn::Blr { .. } | Insn::B { .. } | Insn::Br { .. } | Insn::Ret { .. } | Insn::Eret)) => break,
            _ => out.push(a),
        }
    }
    out
}

/// The stack arguments a call is seen to store: (offset from sp, size) of each store since the call before it, by offset.
pub fn stack_args(p: &Program, call: u64) -> Vec<(i64, i64)> {
    let mut out = vec![];
    // the stores of one call sit right before it; a frame with more locals than this is no argument list
    for a in before(p, call, 400) {
        let ins = &p.insns[&a].1;
        let mut put = |off: i64, size: u8, n: i64| (0..n).for_each(|k| out.push((off + (k << size), 1i64 << size)));
        match *ins {
            Insn::St { size, rn: SP, addr: Addr::Imm { off, mode: Mode::Offset }, .. }
            | Insn::VSt { size, rn: SP, addr: Addr::Imm { off, mode: Mode::Offset }, .. } => put(off, size, 1),
            Insn::Stp { sz, rn: SP, off, mode: Mode::Offset, .. } | Insn::VStp { sz, rn: SP, off, mode: Mode::Offset, .. } => put(off, sz, 2),
            _ => {
                let mut w = vec![];
                writes(ins, &mut w);
                if w.contains(&SP) {
                    break;
                }
            }
        }
    }
    out.sort();
    out.dedup();
    out
}

/// How many 8-byte words of `args` follow each other from sp on. One word may be missing: a nil's payload is not stored.
fn stack_words(args: &[(i64, i64)]) -> u32 {
    let mut end = 0;
    for &(off, size) in args {
        if off > ((end + 7) & !7) + 8 {
            break;
        }
        end = end.max(off + size);
    }
    (end as u64).div_ceil(8) as u32
}

/// Calls out of the image with more stack argument words than `min`, what the runtime hands every callee, and how many.
/// The runtime cannot see how many the callee takes. `swift`: the imports this can be true for. C functions with that many
/// arguments do not exist among the imports, but plenty of calls (stat, memcpy) with a local buffer just stored at sp.
/// `named`: the most words an import's name allows; not every store is seen, and words too many do no harm.
pub fn wide_calls(p: &Program, min: u32, swift: &dyn Fn(usize) -> bool, named: &dyn Fn(usize) -> u32) -> HashMap<u64, u32> {
    let mut out = HashMap::new();
    for (&a, (_, ins)) in &p.insns {
        let leaves = match *ins {
            Insn::Bl { .. } | Insn::B { .. } => callee(p, a).is_some_and(swift),
            Insn::Blr { .. } | Insn::Br { .. } => match p.resolved.get(&a) {
                Some(Resolved::Import(i)) => swift(*i),
                Some(Resolved::Table(_)) => false,
                _ => true,
            },
            _ => false,
        };
        if leaves {
            let n = stack_words(&stack_args(p, a)).max(callee(p, a).map_or(0, named));
            if n > min {
                out.insert(a, n);
            }
        }
    }
    out
}

/// Calls that store more stack words than the callee is handed (`given`), which loses arguments without a trace: the address,
/// the import if it is one, the words stored and given. `named`: the least and the most words an import's name allows;
/// what is stored behind them is the caller's own.
pub fn cut_calls(p: &Program, given: &dyn Fn(Option<usize>, u64) -> Option<u32>, named: &dyn Fn(usize) -> (u32, u32)) -> Vec<(u64, Option<usize>, u32, u32)> {
    let mut out = vec![];
    for (&a, (_, ins)) in &p.insns {
        let to = callee(p, a);
        let leaves = to.is_some() || matches!(*ins, Insn::Blr { .. } | Insn::Br { .. }) && !p.resolved.contains_key(&a);
        if let Some(g) = leaves.then(|| given(to, a)).flatten() {
            let (least, most) = to.map_or((0, u32::MAX), named);
            let n = stack_words(&stack_args(p, a)).clamp(least, most);
            if n > g {
                out.push((a, to, n, g));
            }
        }
    }
    out
}

/// What a call to an import shows about arguments the generic bridge's register-by-register mapping cannot carry. Only the
/// callee's signature decides (bridge.rs CSIGS), so these are candidates for one, found at the call (`--dump-boundary-calls`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Boundary {
    /// x`reg` holds the address of `size` (over 16) bytes the caller copied into its frame right before the call (stored
    /// from registers it loaded there): how Apple arm64 passes an aggregate over 16 bytes by value (a copy, its address in a
    /// register), where x86_64 wants the copy itself on the stack (MEMORY class: secinitd's audit_token_t for
    /// sandbox_proc_getprofilename). A pointer to a struct the caller filled in looks the same.
    Block { reg: u8, size: i64 },
    /// outgoing stack arguments narrower than 8 bytes that share a word or sit off a word boundary: Apple arm64 packs
    /// them at their natural alignment, x86_64 gives each an 8-byte slot (SkyLight's MenuBar.init, audit_write_failure)
    Packed,
}

/// Every call of an import `untyped` says yes to, with what boundary_at finds there.
pub fn boundary_calls(p: &Program, untyped: &dyn Fn(usize) -> bool) -> Vec<(u64, usize, Boundary)> {
    let mut out = vec![];
    for &a in p.insns.keys() {
        if let Some(i) = callee(p, a).filter(|&i| untyped(i)) {
            out.extend(boundary_at(p, a).into_iter().map(|b| (a, i, b)));
        }
    }
    out
}

/// What the code before a call stores into its outgoing area, for swift_sig: the stores at sp since the last call or
/// branch, the last one to each place. A frame of variable size pushes the arguments (`stp x8, x9, [sp, #-32]!`), and
/// unoptimized code goes through a copy of sp.
pub fn outgoing(p: &Program, call: u64) -> crate::swift_sig::Site {
    let mut run = before(p, call, 400);
    run.reverse();
    // places are relative to sp at the start; what each register holds: a place, or a constant, which may stand for several
    // arguments at once
    let mut sp = 0i64;
    let mut place: [Option<i64>; 33] = [None; 33];
    let (mut fixed, mut vfixed) = ([false; 33], [false; 32]);
    fixed[ZR as usize] = true;
    let mut st: Vec<(i64, i64, bool, bool)> = vec![];
    for a in run {
        let ins = &p.insns[&a].1;
        place[SP as usize] = Some(sp);
        // (base, offset, writeback, bytes, registers, vector)
        let store = match *ins {
            Insn::St { size, rt, rn, addr: Addr::Imm { off, mode } } => Some((rn, off, mode, 1i64 << size, [Some(rt), None], false)),
            Insn::VSt { size, rt, rn, addr: Addr::Imm { off, mode } } => Some((rn, off, mode, 1 << size, [Some(rt), None], true)),
            Insn::Stp { sz, rt, rt2, rn, off, mode } => Some((rn, off, mode, 1 << sz, [Some(rt), Some(rt2)], false)),
            Insn::VStp { sz, rt, rt2, rn, off, mode } => Some((rn, off, mode, 1 << sz, [Some(rt), Some(rt2)], true)),
            _ => None,
        };
        if let Some((rn, off, mode, size, regs, v)) = store {
            if let Some(at) = place[rn as usize] {
                let mut to = if mode == Mode::Post { at } else { at + off };
                for r in regs.into_iter().flatten() {
                    st.retain(|s| s.0 < to || s.0 + s.1 > to + size);
                    st.push((to, size, if v { vfixed[r as usize] } else { fixed[r as usize] }, v));
                    to += size;
                }
                if mode != Mode::Offset {
                    if rn == SP {
                        sp = at + off;
                    } else {
                        place[rn as usize] = Some(at + off);
                    }
                }
            }
            continue;
        }
        let (mut w, mut vu) = (vec![], vec![]);
        writes(ins, &mut w);
        ins.vreg_uses(&mut |r| vu.push(r));
        let moved = match *ins {
            Insn::AddSubImm { sf: true, sub, set: false, rn, imm, .. } => place[rn as usize].map(|at| if sub { at - imm as i64 } else { at + imm as i64 }),
            _ => None,
        };
        let constant = matches!(*ins, Insn::MovW { kind, .. } if kind != 3) || matches!(*ins, Insn::LogImm { rn: ZR, .. });
        for r in w {
            if r == SP {
                match moved {
                    Some(at) => sp = at,
                    None => return Default::default(),
                }
            } else if r != ZR {
                place[r as usize] = moved;
                fixed[r as usize] = constant;
            }
        }
        for r in vu {
            vfixed[r as usize] = matches!(*ins, Insn::Movi { .. });
        }
    }
    let stores = st
        .into_iter()
        .filter(|s| (0..0x1000).contains(&(s.0 - sp)))
        .map(|(at, size, fixed, fp)| crate::swift_sig::Store { off: (at - sp) as u16, size: size as u16, fixed, fp })
        .collect();
    // no call keeps v7, so an argument there is set after the last one, maybe before a branch
    let mut v7 = false;
    for a in (1..=400).map(|n| call - 4 * n) {
        match p.insns.get(&a) {
            Some((_, Insn::Bl { off })) if outlined(p, (a as i64 + off) as u64).is_some() => {}
            None | Some((_, Insn::Bl { .. } | Insn::Blr { .. })) => break,
            Some((_, i)) => i.vreg_uses(&mut |r| v7 |= r == 7),
        }
    }
    crate::swift_sig::Site { stores, v7 }
}

/// Swift imports whose arguments may go to the stack: how many calls, the first, and what swift_sig makes of the name
/// alone and of the name with those calls.
pub fn swift_calls(m: &crate::macho::Macho, p: &Program) -> BTreeMap<String, SwiftCalls> {
    use crate::swift_sig::*;
    let sigs: Vec<Option<(Sig, Answer)>> = m.imports.iter().map(|i| signature(&i.name).map(|s| (from_name(&s), s)).filter(|(a, s)| *a != Answer::Plain || s.args.iter().any(|a| matches!(a, Arg::Address(_)))).map(|(a, s)| (s, a))).collect();
    let mut sites: BTreeMap<usize, Vec<u64>> = BTreeMap::new();
    for &a in p.insns.keys() {
        // the jump in the stub itself is no call
        if let Some(i) = callee(p, a).filter(|&i| sigs[i].is_some() && m.sect_at(a).is_none_or(|s| s.ty() != 0x8)) {
            sites.entry(i).or_default().push(a);
        }
    }
    let one = |(i, calls): (usize, Vec<u64>)| {
        let (sig, name) = sigs[i].as_ref().unwrap();
        let st: Vec<_> = calls.iter().map(|&a| outgoing(p, a)).collect();
        let mut all = from_calls(sig, &st);
        if let Answer::Open(_) = all {
            let b = m.imports[i].name.trim_start_matches('_');
            let table = crate::swiftpk_db::SWIFT_PK.iter().find(|e| e.0 == b);
            if let Some(l) = table.and_then(|t| complete(t.1, &st)) {
                all = Answer::Packed(l);
            }
        }
        (m.imports[i].name.clone(), SwiftCalls { calls: calls.len(), first: calls[0], stores: st.into_iter().next().unwrap().stores, by_name: name.clone(), all })
    };
    sites.into_iter().map(one).collect()
}

pub struct SwiftCalls {
    pub calls: usize,
    pub first: u64,
    pub stores: Vec<crate::swift_sig::Store>,
    pub by_name: crate::swift_sig::Answer,
    pub all: crate::swift_sig::Answer,
}

/// boundary_calls at one call: the instructions since the last call, branch or change of sp before it.
pub fn boundary_at(p: &Program, call: u64) -> Vec<Boundary> {
    // stores by base (sp or x29): (offset, bytes, copied: what it stores was loaded in the window, as a by-value copy of
    // a struct that lives elsewhere is made; a stack block literal, an os_log buffer or a zeroed struct is built from
    // addresses and constants); the stores whose register's load is still to be found (index, register, vector); the
    // address each of x0..x7 holds if it is one into the frame (base, offset), None once something else set it
    let mut st: Vec<(u8, i64, i64, bool)> = vec![];
    let mut pending: Vec<(usize, u8, bool)> = vec![];
    let mut regs: [Option<Option<(u8, i64)>>; 8] = [None; 8];
    let mut a = call;
    for _ in 0..400 {
        a -= 4;
        let Some((_, ins)) = p.insns.get(&a) else { break };
        let fb = |rn: u8| rn == SP || rn == 29;
        let mut w = vec![];
        writes(ins, &mut w);
        let mut vu = vec![];
        ins.vreg_uses(&mut |r| vu.push(r));
        pending.retain(|&(k, r, v)| {
            let hit = if v { vu.contains(&r) } else { w.contains(&r) };
            if hit {
                st[k].3 = match *ins {
                    Insn::Ld { rt, .. } | Insn::VLd { rt, .. } => rt == r,
                    Insn::Ldp { rt, rt2, .. } | Insn::VLdp { rt, rt2, .. } => rt == r || rt2 == r,
                    _ => false,
                };
            }
            !hit
        });
        let mut put = |rn: u8, off: i64, size: i64, rt: u8, v: bool| {
            if !v && rt == ZR {
                st.push((rn, off, size, false));
            } else {
                pending.push((st.len(), rt, v));
                st.push((rn, off, size, false));
            }
        };
        match *ins {
            Insn::St { size, rt, rn, addr: Addr::Imm { off, mode: Mode::Offset } } if fb(rn) => put(rn, off, 1 << size, rt, false),
            Insn::VSt { size, rt, rn, addr: Addr::Imm { off, mode: Mode::Offset } } if fb(rn) => put(rn, off, 1 << size, rt, true),
            Insn::Stp { sz, rt, rt2, rn, off, mode: Mode::Offset } if fb(rn) => {
                put(rn, off, 1 << sz, rt, false);
                put(rn, off + (1 << sz), 1 << sz, rt2, false);
            }
            Insn::VStp { sz, rt, rt2, rn, off, mode: Mode::Offset } if fb(rn) => {
                put(rn, off, 1 << sz, rt, true);
                put(rn, off + (1 << sz), 1 << sz, rt2, true);
            }
            Insn::Bl { .. } | Insn::Blr { .. } | Insn::B { .. } | Insn::Br { .. } | Insn::Ret { .. } | Insn::Eret => break,
            _ => {}
        }
        for &r in &w {
            if (r as usize) < 8 && regs[r as usize].is_none() {
                regs[r as usize] = Some(match *ins {
                    Insn::AddSubImm { sf: true, sub, set: false, rn, imm, .. } if fb(rn) => Some((rn, if sub { -(imm as i64) } else { imm as i64 })),
                    _ => None,
                });
            }
        }
        if w.contains(&SP) && !matches!(ins, Insn::St { .. } | Insn::Stp { .. } | Insn::VSt { .. } | Insn::VStp { .. }) {
            break;
        }
    }
    let mut out = vec![];
    let mut blocks: Vec<(u8, i64, i64)> = vec![];
    for (k, r) in regs.iter().enumerate() {
        let Some(Some((base, at))) = *r else { continue };
        // the stores that cover [at, at + n) without a gap, none of them only zeros
        let mut s: Vec<_> = st.iter().filter(|s| s.0 == base && s.1 >= at).collect();
        s.sort_by_key(|s| s.1);
        let (mut end, mut copied) = (at, true);
        for x in s {
            if x.1 > end {
                break;
            }
            end = end.max(x.1 + x.2);
            copied &= x.3;
        }
        if end - at > 16 && copied {
            out.push(Boundary::Block { reg: k as u8, size: end - at });
            blocks.push((base, at, end));
        }
    }
    // the outgoing area: sp-based stores from [sp] on, outside a block, with no word left out
    let mut run: Vec<(i64, i64)> = st
        .iter()
        .filter(|s| s.0 == SP && !blocks.iter().any(|b| b.0 == SP && s.1 >= b.1 && s.1 < b.2))
        .map(|s| (s.1, s.2))
        .collect();
    run.sort();
    run.dedup();
    let mut end = 0;
    run.retain(|s| {
        // one word may be missing (a nil's payload is not stored), as in stack_words
        let k = s.0 >= 0 && s.0 < ((end + 7) & !7) + 8;
        if k {
            end = end.max(s.0 + s.1);
        }
        k
    });
    // a register that points into it makes it a local buffer (os_log's), not arguments
    // and a call with stack arguments has all eight argument registers set before it: narrow locals at [sp] are no
    // arguments of a call that takes fewer (bzero, geteuid)
    let pointed = regs.iter().any(|r| matches!(r, Some(Some((SP, o))) if *o >= 0 && *o < end));
    if !pointed && regs.iter().all(|r| r.is_some()) && run.first().is_some_and(|s| s.0 == 0) && run.iter().any(|s| s.0 % 8 != 0 || (s.1 < 8 && run.iter().any(|o| o != s && o.0 / 8 == s.0 / 8))) {
        out.push(Boundary::Packed);
    }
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

    fn boundaries(body: &[u32]) -> Vec<Boundary> {
        // sub sp, sp, #64, the body, then a call of import 0 through x9
        let m = image(&[&[0xd101_03ff], body, &[ADRP_X9, LDR_X9, BLR_X9, RET]].concat());
        let p = Program::build(&m);
        boundary_calls(&p, &|_| true).into_iter().map(|c| c.2).collect()
    }

    #[test]
    fn by_value_copies_and_packed_stack_words() {
        const LDP_Q0_Q1_X19: u32 = 0xad40_0660;
        const STP_Q0_Q1_SP16: u32 = 0xad00_87e0;
        const ADD_X2_SP16: u32 = 0x9100_43e2;
        // a 32-byte copy (an audit_token_t) whose address goes in x2: by value on arm64
        assert_eq!(boundaries(&[LDP_Q0_Q1_X19, STP_Q0_Q1_SP16, ADD_X2_SP16]), [Boundary::Block { reg: 2, size: 32 }]);
        // the same through x29 (stur q0, [x29, #-32]; stur q1, [x29, #-16]; sub x3, x29, #32)
        assert_eq!(boundaries(&[LDP_Q0_Q1_X19, 0x3c9e_03a0, 0x3c9f_03a1, 0xd100_83a3]), [Boundary::Block { reg: 3, size: 32 }]);
        // zeroed (a struct the callee fills in), 16 bytes (registers on both sides), x2 set to something else after
        assert_eq!(boundaries(&[0xa901_7fff, 0xa902_7fff, ADD_X2_SP16]), []);
        assert_eq!(boundaries(&[0x3d80_07e0, ADD_X2_SP16]), []);
        // built from constants (mov x8, #1; stp x8, x8 twice; a block literal or an initialised struct) is no copy
        assert_eq!(boundaries(&[0xd280_0028, 0xa901_23e8, 0xa902_23e8, ADD_X2_SP16]), []);
        assert_eq!(boundaries(&[LDP_Q0_Q1_X19, STP_Q0_Q1_SP16, ADD_X2_SP16, 0xaa14_03e2]), []);
        // str w8, [sp]; strb w9, [sp, #4]: two arguments in one arm64 stack word; whole words are not
        let x0_7: Vec<u32> = (0..8).map(|r| 0xd280_0000 | r).collect(); // mov x0..x7, #0
        assert_eq!(boundaries(&[&x0_7[..], &[0xb900_03e8, 0x3900_13e9]].concat()), [Boundary::Packed]);
        // the same stores before a call that sets fewer registers: locals
        assert_eq!(boundaries(&[0xb900_03e8, 0x3900_13e9]), []);
        assert_eq!(boundaries(&[0xf900_03e8, 0xf900_07e9]), []);
        // a buffer at sp whose address is passed (os_log_impl's): not arguments
        assert_eq!(boundaries(&[0xb900_03e8, 0x3900_13e9, 0x9100_03e4]), []);
    }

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

    /// A function that stores `words` stack arguments, 100 and up, and calls import 0 through its GOT slot.
    #[cfg(target_os = "linux")]
    fn call_with(words: u32) -> Vec<u32> {
        let frame = 8 * words + 32 & !15;
        let mut v = vec![0xd100_03ff | frame << 10, 0xa900_7bfd | (frame - 16) / 8 << 15]; // sub sp; stp x29, x30
        v.extend((0..8).map(|i| 0xd280_0000 | (i + 1) << 5 | i)); // mov x<i>, #i+1
        v.extend((0..words).flat_map(|k| [0xd280_000a | (100 + k) << 5, 0xf900_03ea | k << 10])); // str x10, [sp, #8k]
        v.extend([ADRP_X9, LDR_X9, BLR_X9, 0xa940_7bfd | (frame - 16) / 8 << 15, 0x9100_03ff | frame << 10, RET]);
        v
    }

    /// Stores the compiler moved to a function of their own (-Osize) belong to the call after it. A helper with a frame, or
    /// one that calls on, ends the search.
    #[test]
    fn outlined_stores_are_seen() {
        let (sub, strb_0, str_8, str_16) = (0xd100_83ff, 0x3900_03e8, 0xf900_07e9, 0xf900_0bea);
        let at = |helper: &[u32]| {
            // sub sp; strb w8, [sp]; bl helper; str x10, [sp, #16]; (the call); ret; helper
            let mut v = vec![sub, strb_0, 0x9400_0006, str_16, ADRP_X9, LDR_X9, BLR_X9, RET];
            v.extend(helper);
            let m = image(&v);
            let p = Program::build(&m);
            let call = *p.insns.iter().find(|(_, (w, _))| *w == BLR_X9).unwrap().0;
            let mut st: Vec<_> = outgoing(&p, call).stores.iter().map(|s| (s.off, s.size)).collect();
            st.sort();
            (st, stack_args(&p, call))
        };
        assert_eq!(at(&[str_8, RET]), (vec![(0, 1), (8, 8), (16, 8)], vec![(0, 1), (8, 8), (16, 8)]));
        assert_eq!(at(&[sub, str_8, 0x9100_83ff, RET]), (vec![(16, 8)], vec![(16, 8)]));
        assert_eq!(at(&[str_8, 0x1400_0000]), (vec![(16, 8)], vec![(16, 8)]));
    }

    #[test]
    fn stack_words_in_a_row() {
        assert_eq!(stack_words(&[]), 0);
        assert_eq!(stack_words(&[(0, 8), (8, 1), (16, 8)]), 3);
        // a nil whose payload is not stored, then a local far above
        assert_eq!(stack_words(&[(0, 8), (16, 1), (24, 8), (64, 8)]), 4);
        assert_eq!(stack_words(&[(32, 8)]), 0);
    }

    /// Both backends' code for a call with 22 stack words, run with the real runtime: the callee gets them all.
    /// tests/stack_words/main.c; needs clang.
    #[test]
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    fn callee_gets_every_stack_word() {
        use std::path::Path;
        use std::process::Command;
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let cc = std::env::var("M27AOT_CC").unwrap_or_else(|_| "clang".into());
        if Command::new(&cc).arg("--version").output().is_err() {
            eprintln!("no {cc}: skipped");
            return;
        }
        let mut m = image(&call_with(22));
        m.imports.push(crate::macho::Import { name: "_$s4Test4wideyyF".into(), lib_ordinal: 1, weak: false });
        let p = Program::build(&m);
        let mut lf = crate::lift::Lifter::new(&m, &p);
        lf.wide = wide_calls(&p, crate::bridge::STACK_WORDS, &|i| crate::bridge::may_be_wide(&m.imports[i].name), &|_| 0);
        assert_eq!(lf.wide.values().collect::<Vec<_>>(), [&22]);
        assert!(wide_calls(&p, 22, &|_| true, &|_| 0).is_empty());
        assert!(wide_calls(&p, 16, &|_| false, &|_| 40).is_empty());
        // stores nobody sees: the name's count
        assert_eq!(wide_calls(&p, 16, &|_| true, &|_| 40).into_values().collect::<Vec<_>>(), [40]);

        let dir = std::env::temp_dir().join(format!("m27aot-stack-words-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut c = String::from("#include \"aot.h\"\nvoid B_0(cpu_t *c);\n");
        lf.lift_unit(&p.units[0], &mut c);
        std::fs::write(dir.join("lift.c"), c).unwrap();
        let (s, mut c) = crate::bridge::emit(&[(0, m.imports[0].name.clone())]);
        c.push_str(&crate::bridge::icsig_table(&[]));
        std::fs::write(dir.join("bridge.s"), s).unwrap();
        std::fs::write(dir.join("bridge.c"), c).unwrap();
        #[allow(unused_mut)]
        let mut lifted = vec!["lift.c"];
        #[cfg(feature = "cranelift")]
        {
            let o = crate::clif::build_for("x86_64-unknown-linux-gnu", &m, &p, 1, &lf, &|_| false).unwrap();
            assert!(o.fallback.is_empty());
            std::fs::write(dir.join("clif.o"), o.obj).unwrap();
            lifted.push("clif.o");
        }
        let run = |c: &mut Command| {
            let o = c.output().unwrap();
            (o.status.success(), format!("{}\n{}{}", o.status, String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr)))
        };
        let outs: Vec<_> = lifted
            .iter()
            .map(|code| {
                let (ok, out) = run(Command::new(&cc)
                    .args(["--target=x86_64-linux-gnu", "-D_GNU_SOURCE", "-O1", "-w", "-Wno-error=incompatible-pointer-types", "-Wno-int-conversion"])
                    .args(["-no-pie", "-Wl,--unresolved-symbols=ignore-all", "-I"])
                    .arg(root.join("tests/linux_rt"))
                    .arg("-I")
                    .arg(root.join("rt"))
                    .args([root.join("tests/stack_words/main.c"), root.join("rt/aot_x86.s")])
                    .args([dir.join(code), dir.join("bridge.c"), dir.join("bridge.s")])
                    .args(["-lm", "-pthread", "-o"])
                    .arg(dir.join("t")));
                if ok { run(&mut Command::new(dir.join("t"))) } else { (ok, out) }
            })
            .collect();
        let _ = std::fs::remove_dir_all(&dir);
        for (code, (ok, out)) in lifted.iter().zip(outs) {
            assert!(ok, "{code}: {out}");
        }
    }
}
