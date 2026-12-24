//! `--dump-stack-args`, `--dump-packed-calls`, `--dump-fp-calls` and `--dump-variadic-sends`: where arguments past the registers cross between arm64 and x86_64
//! code. Apple's arm64 packs stack arguments to their natural size; x86_64 gives each one an 8-byte word, and the
//! generic bridges copy words. A packed area at such a crossing needs a signature.
use crate::cfg::{ArgScan, Program};
use crate::decode::{Addr, Insn, Mode, SP, ZR};
use crate::macho::{Fixup, Macho};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

/// A function that reads arguments beyond x5. Prints as `0x100000120 PACKED x7 4:4 8:8f`: x6 and x7 if read, then the
/// loads from the incoming stack area as offset:bytes, with f for a SIMD/FP load.
pub struct StackArgs {
    pub entry: u64,
    pub scan: ArgScan,
}

impl StackArgs {
    /// A narrow or unaligned load is the packed arm64 layout.
    pub fn packed(&self) -> bool {
        self.scan.loads.iter().any(|l| l.1 < 8 || l.0 % 8 != 0)
    }
}

impl fmt::Display for StackArgs {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "{:#x}", self.entry)?;
        for (on, s) in [(self.packed(), "PACKED"), (self.scan.x6, "x6"), (self.scan.x7, "x7")] {
            if on {
                write!(f, " {s}")?;
            }
        }
        for (off, size, int) in &self.scan.loads {
            write!(f, " {off}:{size}{}", if *int { "" } else { "f" })?;
        }
        Ok(())
    }
}

/// The functions that read arguments beyond x5 and whose address the image takes (a data pointer, or adr / adrp+add in
/// code): x86_64 code enters those through aot_enter's word mapping. `all`: every function, address taken or not.
pub fn stack_args(m: &Macho, p: &Program, all: bool) -> Vec<StackArgs> {
    let taken: BTreeSet<u64> = if all { p.entry_of.keys().copied().collect() } else { taken_addresses(m, p) };
    taken
        .into_iter()
        .filter(|t| p.entry_of.contains_key(t))
        .map(|entry| StackArgs { entry, scan: p.arg_scan(&m.imports, entry) })
        .filter(|a| a.scan.x6 || a.scan.x7 || !a.scan.loads.is_empty())
        .collect()
}

fn taken_addresses(m: &Macho, p: &Program) -> BTreeSet<u64> {
    let mut taken: BTreeSet<u64> =
        m.fixups.values().filter_map(|f| if let Fixup::Rebase { target, .. } = f { Some(*target) } else { None }).collect();
    // 32-bit relative pointers in data (Swift metadata, relative method lists), as link.rs retargets them
    for sc in m.segs.iter().filter(|g| g.name != "__LINKEDIT").flat_map(|g| g.sects.iter()) {
        if sc.flags & 0x8000_0400 != 0 || matches!(sc.flags & 0xff, 0x1 | 0xc | 0x12) {
            continue;
        }
        let Some(fo) = m.off_of(sc.addr) else { continue };
        let mut o = 0u64;
        while o + 4 <= sc.size {
            let (at, loc) = (fo + o as usize, sc.addr + o);
            o += 4;
            if m.fixups.contains_key(&(loc & !7)) || at + 4 > m.data.len() {
                continue;
            }
            let v = i32::from_le_bytes(m.data[at..at + 4].try_into().unwrap()) as i64;
            let rel = if sc.ty() == 0x16 { m.base } else { loc };
            let t = (rel as i64 + v) as u64;
            if v != 0 && p.entry_of.contains_key(&t) {
                taken.insert(t);
            }
        }
    }
    let mut page = [None::<u64>; 32];
    for (&a, (_, ins)) in &p.insns {
        match *ins {
            Insn::Adrp { rd, imm } if rd < 32 => page[rd as usize] = Some(((a & !0xfff) as i64 + imm) as u64),
            Insn::Adr { imm, .. } => {
                taken.insert((a as i64 + imm) as u64);
            }
            Insn::AddSubImm { sf: true, sub: false, set: false, rn, imm, .. } if rn < 32 => {
                if let Some(pg) = page[rn as usize] {
                    taken.insert(pg + imm as u64);
                }
            }
            _ => {}
        }
    }
    taken
}

/// Imports called with packed stack arguments: a store to [sp, #k] in the call's block with k not a multiple of 8, or
/// narrow stores sharing one 8-byte word. Import name -> (number of such calls, the first one's address and stores).
pub fn packed_calls(m: &Macho, p: &Program) -> BTreeMap<String, (usize, String)> {
    let mut st: Vec<(i64, i64)> = vec![];
    let mut per: BTreeMap<String, (usize, String)> = BTreeMap::new();
    for (&a, (_, ins)) in &p.insns {
        if p.starts.contains(&a) {
            st.clear();
        }
        match *ins {
            Insn::St { size, rn: SP, addr: Addr::Imm { off, mode: Mode::Offset }, .. }
            | Insn::VSt { size, rn: SP, addr: Addr::Imm { off, mode: Mode::Offset }, .. } => st.push((off, 1 << size)),
            Insn::Stp { sz, rn: SP, off, mode: Mode::Offset, .. } | Insn::VStp { sz, rn: SP, off, mode: Mode::Offset, .. } => {
                st.push((off, 1 << sz));
                st.push((off + (1 << sz), 1 << sz));
            }
            Insn::Bl { off } => {
                if let Some(i) = p.stub_import((a as i64 + off) as u64) {
                    let run = outgoing(&st);
                    let shared = |s: &(i64, i64)| s.1 < 8 && run.iter().any(|o| o != s && o.0 / 8 == s.0 / 8);
                    if run.iter().any(|s| s.0 % 8 != 0 || shared(s)) {
                        let e = per.entry(m.imports[i].name.clone()).or_insert_with(|| (0, format!("{a:#x} {run:?}")));
                        e.0 += 1;
                    }
                }
                st.clear();
            }
            Insn::Blr { .. } | Insn::B { .. } | Insn::Br { .. } | Insn::Ret { .. } => st.clear(),
            _ => {}
        }
    }
    per
}

/// Selectors whose sends hand over words on the stack though the arguments they name fit in the registers: variadic methods, which
/// @encode does not show and, for private ones, no header. Locals at [sp] in a function without stack arguments look the
/// same, so a few such sends among many mean nothing.
#[derive(Default)]
pub struct Sends {
    /// sends with words on the stack
    pub stack: usize,
    /// of those: the last word is zero (a list that ends in nil)
    pub zero: usize,
    /// of those: a register holds a constant string with a % in it
    pub format: usize,
    pub all: usize,
    /// the first one's address and stores
    pub first: String,
}

pub fn variadic_sends(m: &Macho, p: &Program) -> BTreeMap<String, Sends> {
    let ptr = |at: u64| match m.fixups.get(&at) {
        Some(Fixup::Rebase { target, .. }) => m.off_of(*target).map(|o| crate::macho::cstr(&m.data, o)),
        _ => None,
    };
    let mut per: BTreeMap<String, Sends> = BTreeMap::new();
    let mut b = Block::default();
    for (&a, (_, ins)) in &p.insns {
        if p.starts.contains(&a) {
            b = Block::default();
        }
        match *ins {
            Insn::St { size, rt, rn: SP, addr: Addr::Imm { off, mode: Mode::Offset } } => b.store(off, 1 << size, rt == ZR),
            Insn::VSt { size, rn: SP, addr: Addr::Imm { off, mode: Mode::Offset }, .. } => b.store(off, 1 << size, false),
            Insn::Stp { sz, rt, rt2, rn: SP, off, mode: Mode::Offset } => {
                b.store(off, 1 << sz, rt == ZR);
                b.store(off + (1 << sz), 1 << sz, rt2 == ZR);
            }
            Insn::VStp { sz, rn: SP, off, mode: Mode::Offset, .. } => {
                b.store(off, 1 << sz, false);
                b.store(off + (1 << sz), 1 << sz, false);
            }
            Insn::AddSubImm { sub: false, set: false, rd, rn: SP, imm, .. } if rd != SP => b.vars = b.vars.min(imm as i64),
            Insn::AddSubImm { sub: false, set: false, rd, rn, imm, .. } if b.addr.contains_key(&rn) => {
                b.addr.insert(rd, b.addr[&rn] + imm as u64);
            }
            Insn::Adrp { rd, imm } => {
                b.addr.insert(rd, page(a, imm));
            }
            Insn::Ld { size: 3, rt: 1, rn, addr: Addr::Imm { off, mode: Mode::Offset }, .. } if b.addr.contains_key(&rn) => {
                b.sel = ptr((b.addr[&rn] as i64 + off) as u64);
            }
            Insn::Bl { off } => {
                let to = (a as i64 + off) as u64;
                let sel = match (p.insns.get(&to), p.insns.get(&(to + 4))) {
                    // an __objc_stubs entry, which loads the selector itself
                    (Some(&(_, Insn::Adrp { rd: 1, imm })), Some(&(_, Insn::Ld { size: 3, rt: 1, rn: 1, addr: Addr::Imm { off, .. }, .. }))) => ptr((page(to, imm) as i64 + off) as u64),
                    _ => b.sel.take().filter(|_| p.stub_import(to).is_some_and(|i| m.imports[i].name.starts_with("_objc_msgSend"))),
                };
                let named = sel.as_ref().map_or(0, |s| s.matches(':').count()) as u8;
                if let Some(s) = sel.filter(|_| named <= 6) {
                    let run = outgoing(&b.st);
                    let e = per.entry(s).or_default();
                    e.all += 1;
                    if let Some(last) = run.last().filter(|l| l.0 + l.1 <= b.vars) {
                        if e.stack == 0 {
                            e.first = format!("{a:#x} {run:?}");
                        }
                        e.stack += 1;
                        e.zero += b.zero.contains(&last.0) as usize;
                        // a constant NSString: isa, flags, characters, length
                        e.format += b.addr.range(2..2 + named).any(|(_, &s)| ptr(s + 16).is_some_and(|s| s.contains('%'))) as usize;
                    }
                }
                b = Block::default();
            }
            Insn::Blr { .. } | Insn::B { .. } | Insn::Br { .. } | Insn::Ret { .. } => b = Block::default(),
            _ => {}
        }
    }
    per.retain(|_, v| v.stack > 0);
    per
}

/// What the instructions since the last branch did, for `variadic_sends`.
struct Block {
    st: Vec<(i64, i64)>,
    /// the stores of a zero
    zero: Vec<i64>,
    /// the constant addresses registers hold
    addr: BTreeMap<u8, u64>,
    sel: Option<String>,
    /// the lowest address taken in the frame: what lies from there on is a variable, not an argument
    vars: i64,
}

impl Default for Block {
    fn default() -> Block {
        Block { st: vec![], zero: vec![], addr: BTreeMap::new(), sel: None, vars: i64::MAX }
    }
}

impl Block {
    fn store(&mut self, off: i64, bytes: i64, zero: bool) {
        self.st.push((off, bytes));
        self.zero.retain(|&z| z != off);
        if zero {
            self.zero.push(off);
        }
    }
}

fn page(at: u64, imm: i64) -> u64 {
    ((at & !0xfff) as i64 + imm) as u64
}

/// The outgoing argument area among a block's stores (offset, bytes): those from [sp] on with no word left out. Locals
/// sit higher up.
fn outgoing(st: &[(i64, i64)]) -> Vec<(i64, i64)> {
    let mut run = st.to_vec();
    run.sort();
    run.dedup();
    if run.first().is_none_or(|s| s.0 != 0) {
        return vec![];
    }
    let mut end = 0;
    run.retain(|s| {
        let k = s.0 < (end + 7) / 8 * 8 + 8 && (s.0 > 0 || end == 0);
        if k {
            end = end.max(s.0 + s.1);
        }
        k
    });
    run
}

/// The vector registers an instruction reads and the one or two it sets, with the width set (s, d or q). None: a rare form
/// this does not take apart.
fn vregs(ins: &Insn) -> Option<(Vec<u8>, Vec<(u8, char)>)> {
    let w = |sz: u8| if sz <= 2 { 's' } else if sz == 3 { 'd' } else { 'q' };
    let ft = |t: u8| if t == 1 { 'd' } else { 's' };
    let q = |q: bool| if q { 'q' } else { 'd' };
    Some(match *ins {
        Insn::VLd { size, rt, .. } => (vec![], vec![(rt, w(size))]),
        Insn::VLdp { sz, rt, rt2, .. } => (vec![], vec![(rt, w(sz)), (rt2, w(sz))]),
        Insn::VSt { rt, .. } => (vec![rt], vec![]),
        Insn::VStp { rt, rt2, .. } => (vec![rt, rt2], vec![]),
        Insn::Movi { q: true, imm: 0, rd } => (vec![], vec![(rd, '0')]), // movi v0.2d, #0: a zero of any width
        Insn::Movi { q: false, imm: 0, rd } => (vec![], vec![(rd, '0')]),
        Insn::Movi { q: wide, rd, .. } => (vec![], vec![(rd, q(wide))]),
        Insn::FmovI { ftype, rd, .. } => (vec![], vec![(rd, ft(ftype))]),
        Insn::FmovR { ftype, rd, rn } | Insn::Fp1 { ftype, rd, rn, .. } => (vec![rn], vec![(rd, ft(ftype))]),
        Insn::Fp2 { ftype, rd, rn, rm, .. } | Insn::Fcsel { ftype, rd, rn, rm, .. } => (vec![rn, rm], vec![(rd, ft(ftype))]),
        Insn::Fp3 { ftype, rd, rn, rm, ra, .. } => (vec![rn, rm, ra], vec![(rd, ft(ftype))]),
        Insn::Fcvt { to, rd, rn, .. } => (vec![rn], vec![(rd, ft(to))]),
        Insn::FmovFromG { sf, top: false, rd, .. } => (vec![], vec![(rd, if sf { 'd' } else { 's' })]),
        Insn::CvtIF { ftype, rd, .. } => (vec![], vec![(rd, ft(ftype))]),
        Insn::FmovToG { rn, .. } | Insn::Umov { rn, .. } | Insn::CvtFI { rn, .. } => (vec![rn], vec![]),
        Insn::Fcmp { rn, rm, zero, .. } => (if zero { vec![rn] } else { vec![rn, rm] }, vec![]),
        Insn::Fccmp { rn, rm, .. } => (vec![rn, rm], vec![]),
        Insn::DupS { size, rd, rn, .. } => (vec![rn], vec![(rd, w(size))]),
        Insn::VDupE { q: wide, rd, rn, .. } => (vec![rn], vec![(rd, q(wide))]),
        Insn::VDupG { q: wide, rd, .. } => (vec![], vec![(rd, q(wide))]),
        Insn::VLog { q: wide, rd, rn, rm, .. } => (if rn == rm { vec![rn] } else { vec![rn, rm] }, vec![(rd, if rn == rm { 'm' } else { q(wide) })]),
        Insn::VArith { q: wide, rd, rn, rm, .. } => (vec![rn, rm], vec![(rd, q(wide))]),
        Insn::InsE { rd, rn, .. } => (vec![rd, rn], vec![(rd, 'q')]),
        Insn::InsG { rd, .. } => (vec![rd], vec![(rd, 'q')]),
        Insn::VFp { sz, n, rd, rn, rm, .. } => (vec![rd, rn, rm], vec![(rd, if n == 1 { ft(sz) } else { 'q' })]),
        Insn::VExt { q: wide, rd, rn, rm, .. } | Insn::VPerm { q: wide, rd, rn, rm, .. } => (vec![rn, rm], vec![(rd, q(wide))]),
        _ => {
            // the others: none if the instruction has no vector register at all
            return if ins.name() == "simd-fp" { None } else { Some((vec![], vec![])) };
        }
    })
}

/// What a call shows of the vector registers it hands over and takes back: `args`, the width each of v0..v7 was set with
/// since the call before (`-` for one that was not; `0` a zero, `m` a register copy), and `ret`, which of v0..v3 the
/// caller reads before it sets them. `gp`, what each of x0..x7 was last set to: `v` a value, `#0` zero, `o` an address in
/// the caller's frame with nothing stored there since the call before (a buffer to fill in), `[32@sp+16]` one with 32 bytes
/// stored from there on (a struct by reference, or on arm64 one over 16 bytes by value). Two or more results in s registers, or a result in v2 or v3, are a struct arm64
/// returns register by register, and x86_64 packed or in memory; four arguments in a row may be a CGRect.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct FpCall {
    pub args: String,
    pub gp: String,
    pub ret: String,
}

pub fn fp_call(p: &Program, call: u64) -> FpCall {
    let mut args = ['-'; 8];
    // the frame address each x register holds, once its last write is found; the stores into the frame
    let mut gp: [Option<Result<(u8, i64), bool>>; 8] = [None; 8];
    let mut st: Vec<(u8, i64, i64)> = vec![];
    let mut a = call;
    for _ in 0..300 {
        a -= 4;
        let Some((_, ins)) = p.insns.get(&a) else { break };
        if matches!(ins, Insn::Bl { .. } | Insn::Blr { .. } | Insn::B { .. } | Insn::Br { .. } | Insn::Ret { .. } | Insn::Eret) {
            break;
        }
        for (r, w) in vregs(ins).map(|v| v.1).unwrap_or_default() {
            if r < 8 && args[r as usize] == '-' {
                args[r as usize] = w;
            }
        }
        let fb = |r: u8| r == SP || r == 29;
        match *ins {
            Insn::St { size, rn, addr: Addr::Imm { off, mode: Mode::Offset }, .. } | Insn::VSt { size, rn, addr: Addr::Imm { off, mode: Mode::Offset }, .. }
                if fb(rn) => st.push((rn, off, 1 << size)),
            Insn::Stp { sz, rn, off, mode: Mode::Offset, .. } | Insn::VStp { sz, rn, off, mode: Mode::Offset, .. } if fb(rn) => st.push((rn, off, 2 << sz)),
            _ => {}
        }
        let mut w = vec![];
        crate::cfg::writes(ins, &mut w);
        for &r in w.iter().filter(|&&r| r < 8) {
            gp[r as usize].get_or_insert(match *ins {
                Insn::AddSubImm { sf: true, sub, set: false, rn, imm, .. } if fb(rn) => Ok((rn, if sub { -(imm as i64) } else { imm as i64 })),
                Insn::MovW { kind: 2, imm16: 0, .. } | Insn::LogSh { rn: ZR, rm: ZR, inv: false, .. } => Err(true),
                _ => Err(false),
            });
        }
    }
    st.sort();
    let gp = gp.map(|g| match g {
        None => "-".to_string(),
        Some(Err(zero)) => if zero { "#0" } else { "v" }.to_string(),
        Some(Ok((base, at))) => {
            let end = st.iter().filter(|s| s.0 == base && s.1 >= at).fold(at, |e, s| if s.1 <= e { e.max(s.1 + s.2) } else { e });
            if end == at { "o".to_string() } else { format!("[{}@{}{at:+}]", end - at, if base == SP { "sp" } else { "fp" }) }
        }
    });
    let (mut ret, mut done) = (['-'; 4], [false; 4]);
    // a tail call's results are read by the caller's caller; what follows it is another function
    let returns = p.insns.get(&call).is_some_and(|i| matches!(i.1, Insn::Bl { .. } | Insn::Blr { .. }));
    let mut a = call;
    for _ in 0..if returns { 80 } else { 0 } {
        a += 4;
        let Some((_, ins)) = p.insns.get(&a) else { break };
        if matches!(ins, Insn::Bl { .. } | Insn::Blr { .. } | Insn::B { .. } | Insn::Br { .. } | Insn::Ret { .. } | Insn::Eret) {
            break;
        }
        let Some((r, w)) = vregs(ins) else { continue };
        let width = match *ins {
            Insn::VSt { size, .. } => if size <= 2 { 's' } else if size == 3 { 'd' } else { 'q' },
            Insn::VStp { sz, .. } => if sz <= 2 { 's' } else if sz == 3 { 'd' } else { 'q' },
            _ => w.first().map_or('r', |x| x.1),
        };
        for r in r.into_iter().filter(|&r| r < 4) {
            if !std::mem::replace(&mut done[r as usize], true) {
                ret[r as usize] = width;
            }
        }
        w.iter().filter(|x| x.0 < 4).for_each(|x| done[x.0 as usize] = true);
    }
    let text = |c: &[char]| c.iter().collect::<String>().trim_end_matches('-').to_string();
    FpCall { args: text(&args), gp: gp.concat().trim_end_matches('-').to_string(), ret: text(&ret) }
}

/// Every import `untyped` says yes to whose calls hand over two or more vector registers in a row from v0, or take back
/// more than v0 (`all`: every call): name -> each shape seen, how often and where first.
pub fn fp_calls(m: &Macho, p: &Program, untyped: &dyn Fn(usize) -> bool, all: bool) -> BTreeMap<String, BTreeMap<FpCall, (usize, u64)>> {
    let mut per: BTreeMap<String, BTreeMap<FpCall, (usize, u64)>> = BTreeMap::new();
    for &a in p.insns.keys() {
        let Some(i) = crate::callsites::callee(p, a).filter(|&i| untyped(i)) else { continue };
        let c = fp_call(p, a);
        if all || c.args.chars().take_while(|&x| x != '-').count() >= 2 || c.ret.len() >= 2 {
            per.entry(m.imports[i].name.clone()).or_default().entry(c).or_insert((0, a)).0 += 1;
        }
    }
    per
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::macho::Import;

    const CODE: u64 = 0x1_0000_0100;
    const RET: u32 = 0xd65f_03c0;

    #[test]
    fn stack_args_lists_taken_functions_that_read_past_x5() {
        let code = [
            0x1000_0088, // adr x8, CODE+0x10
            0xaa05_03e0, // mov x0, x5: still a register both sides have
            RET,
            RET,
            0xb940_07e9, // CODE+0x10, taken by the adr: ldr w9, [sp, #4]
            RET,
            0xaa07_03e0, // CODE+0x18, taken by a data pointer: mov x0, x7
            0xfd40_03e0, // ldr d0, [sp]
            RET,
            0xaa06_03e0, // CODE+0x24, only called: mov x0, x6
            RET,
        ];
        let mut m = crate::cfg::tests::image(&code);
        m.func_starts.extend([CODE + 0x10, CODE + 0x18, CODE + 0x24]);
        m.fixups.insert(0x1_0000_4100, Fixup::Rebase { target: CODE + 0x18, high8: 0 });
        let p = Program::build(&m);
        let list = |all| stack_args(&m, &p, all).iter().map(|a| a.to_string()).collect::<Vec<_>>();
        assert_eq!(list(false), ["0x100000110 PACKED 4:4", "0x100000118 x7 0:8f"]);
        assert_eq!(list(true), ["0x100000110 PACKED 4:4", "0x100000118 x7 0:8f", "0x100000124 x6"]);
    }

    /// packed_calls for one function that does `stores`, calls import `_f` through its stub and returns.
    fn calls(stores: &[u32]) -> Vec<(String, usize, String)> {
        let mut code = stores.to_vec();
        code.extend([0x9400_0002, RET, 0x9000_0028, 0xf940_0908, 0xd61f_0100]); // bl stub; ret; stub: adrp, ldr, br x8
        let mut m = crate::cfg::tests::image(&code);
        m.func_starts.push(CODE + 4 * (stores.len() as u64 + 2));
        m.imports = vec![Import { name: "_f".into(), lib_ordinal: 1, weak: false }];
        let p = Program::build(&m);
        packed_calls(&m, &p).into_iter().map(|(k, (n, first))| (k, n, first)).collect()
    }

    #[test]
    fn packed_calls_lists_imports_given_packed_stack_arguments() {
        const STR_W8_SP: u32 = 0xb900_03e8; // str w8, [sp]
        const STR_W9_SP_4: u32 = 0xb900_07e9; // str w9, [sp, #4]
        const STP_X8_X9_SP: u32 = 0xa900_27e8; // stp x8, x9, [sp]
        const STR_W9_SP_20: u32 = 0xb900_23e9; // str w9, [sp, #0x20]
        const STR_W8_SP_24: u32 = 0xb900_27e8; // str w8, [sp, #0x24]
        // two ints in one word
        assert_eq!(calls(&[STR_W8_SP, STR_W9_SP_4]), [("_f".to_string(), 1, "0x100000108 [(0, 4), (4, 4)]".to_string())]);
        // a word each is what the bridge copies, and so is one int alone in its word
        assert!(calls(&[STP_X8_X9_SP]).is_empty());
        assert!(calls(&[STR_W8_SP]).is_empty());
        // locals above the outgoing area, or with no stack argument at all
        assert!(calls(&[STP_X8_X9_SP, STR_W9_SP_20, STR_W8_SP_24]).is_empty());
        assert!(calls(&[STR_W9_SP_20, STR_W8_SP_24]).is_empty());
    }

    #[test]
    fn variadic_sends_have_words_on_the_stack_their_selector_does_not_name() {
        const DATA: u64 = 0x1_0000_4100;
        // `before`, then a call of a stub that loads the selector from DATA: "f:" at CODE + 0x100
        let sends = |before: &[u32]| {
            let mut code = before.to_vec();
            code.extend([0x9400_0002, RET, 0x9000_0021, 0xf940_8021, 0xd61f_0200]); // bl stub; ret; stub: adrp x1; ldr x1, [x1, #0x100]; br x16
            code.resize(0x40, RET);
            code.extend([0x003a_6600]); // "\0f:\0"
            let mut m = crate::cfg::tests::image(&code);
            m.func_starts.push(CODE + 4 * (before.len() as u64 + 2));
            m.fixups.insert(DATA, Fixup::Rebase { target: CODE + 0x101, high8: 0 });
            let p = Program::build(&m);
            variadic_sends(&m, &p).into_iter().map(|(s, v)| (s, v.stack, v.zero, v.all)).collect::<Vec<_>>()
        };
        const STP_X8_XZR_SP: u32 = 0xa900_7fe8; // stp x8, xzr, [sp]
        const STP_X8_X9_SP: u32 = 0xa900_27e8;
        const ADD_X2_SP_8: u32 = 0x9100_23e2; // add x2, sp, #8
        assert_eq!(sends(&[STP_X8_XZR_SP]), [("f:".to_string(), 1, 1, 1)]);
        assert_eq!(sends(&[STP_X8_X9_SP]), [("f:".to_string(), 1, 0, 1)]);
        // nothing on the stack; variables, one of them handed over by address
        assert!(sends(&[RET]).is_empty());
        assert!(sends(&[STP_X8_X9_SP, ADD_X2_SP_8]).is_empty());
    }

    #[test]
    fn fp_calls_show_structs_of_doubles() {
        // the shape of a call of `_f` after `before`, followed by `after`
        let shape = |before: &[u32], after: &[u32]| {
            let mut code = before.to_vec();
            code.push(0x9400_0000 | (after.len() as u32 + 2)); // bl stub
            code.extend(after);
            code.extend([RET, 0x9000_0028, 0xf940_0908, 0xd61f_0100]); // ret; stub: adrp, ldr, br x8
            let mut m = crate::cfg::tests::image(&code);
            m.func_starts.push(CODE + 4 * (before.len() + after.len() + 2) as u64);
            m.imports = vec![Import { name: "_f".into(), lib_ordinal: 1, weak: false }];
            let p = Program::build(&m);
            let c = fp_call(&p, CODE + 4 * before.len() as u64);
            format!("{}|{}|{}", c.gp, c.args, c.ret)
        };
        const LDP_D0_D1: u32 = 0x6d40_0660; // ldp d0, d1, [x19]
        const LDP_D2_D3: u32 = 0x6d41_0e62; // ldp d2, d3, [x19, #16]
        const STP_D0_D1: u32 = 0x6d00_0660;
        const STP_D2_D3: u32 = 0x6d01_0e62;
        // a rect in, a rect out; x0 = 0
        assert_eq!(shape(&[LDP_D0_D1, LDP_D2_D3, 0xd280_0000], &[STP_D0_D1, STP_D2_D3]), "#0|dddd|dddd");
        // v0 set again before it is read is no result
        assert_eq!(shape(&[], &[LDP_D0_D1, STP_D0_D1]), "||");
        // 32 bytes copied to the frame and their address in x0, a buffer in x1: ldp q0, q1, [x19]; stp q0, q1, [sp, #16]
        assert_eq!(shape(&[0xad40_0660, 0xad00_87e0, 0x9100_43e0, 0x9101_03e1], &[]), "[32@sp+16]o|qq|");
    }
}
