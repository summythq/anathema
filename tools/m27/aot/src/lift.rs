//! arm64 -> C lifter. Each unit becomes one C function `void U_<addr>(cpu_t *restrict c, u32 e)`
//! that works on the per-thread register file `c`. Flags live in locals.

use crate::cfg::{Program, Resolved, Unit};
use crate::decode::{Addr, AtomOp, BarKind, Ext, ExcKind, FOp, IOp, Insn, LogOp, Mode, Sh, SP, ZR};
use crate::macho::Macho;
use std::collections::BTreeSet;
use std::fmt::Write;

/// Debugging: `AOT_PROBE=pc,pc,...` (arm addresses, hex) at recompile time makes the lifted code dump
/// the registers and the frame (`aot_probe`) to stderr before each of those instructions.
pub(crate) fn probe_pcs() -> &'static std::collections::HashSet<u64> {
    static P: std::sync::OnceLock<std::collections::HashSet<u64>> = std::sync::OnceLock::new();
    P.get_or_init(|| {
        std::env::var("AOT_PROBE")
            .unwrap_or_default()
            .split(',')
            .filter_map(|x| u64::from_str_radix(x.trim().trim_start_matches("0x"), 16).ok())
            .collect()
    })
}

pub struct Lifter<'a> {
    pub m: &'a Macho,
    pub p: &'a Program,
    /// imports that lifted code calls (index into m.imports)
    pub used_imports: BTreeSet<usize>,
    pub unsup: std::collections::BTreeMap<String, usize>,
    /// unsupported words no control flow inside their unit reaches (data in __text)
    pub dead_unsup: std::collections::BTreeMap<String, usize>,
    /// what call sites say about imports no table knows (callsites.rs)
    pub hints: std::collections::HashMap<u64, crate::callsites::Hint>,
    /// calls out of the image with more stack argument words than the runtime passes on by itself
    pub wide: std::collections::HashMap<u64, u32>,
    /// the bridges that takes: import, and what to do before the plain call
    pub hinted: BTreeSet<(usize, crate::bridge::Extra)>,
    /// entries with no room for a jump, and the addresses of them that code computes (entries.rs)
    pub noroom: BTreeSet<u64>,
    pub refs: crate::entries::CodeRefs,
    pub(crate) live: std::collections::HashSet<u64>,
    /// the unit being lifted keeps NZCV live across unit boundaries (in c->nzcv)
    fl: bool,
}

/// Does lifted C read or write the flags? Flag-setting helpers and the N/Z/C/V names.
fn mentions_flags(body: &str) -> bool {
    const NAMES: [&str; 13] =
        ["N", "Z", "C", "V", "ADDS64", "SUBS64", "ADDS32", "SUBS32", "ADCS64", "ADCS32", "LOGS64", "LOGS32", "FCMP"];
    let b = body.as_bytes();
    let id = |c: u8| c.is_ascii_alphanumeric() || c == b'_';
    let mut i = 0;
    while i < b.len() {
        if id(b[i]) && (i == 0 || !id(b[i - 1])) {
            let mut j = i;
            while j < b.len() && id(b[j]) {
                j += 1;
            }
            if NAMES.contains(&&body[i..j]) {
                return true;
            }
            i = j;
        } else {
            i += 1;
        }
    }
    false
}

fn x(r: u8) -> String {
    match r {
        ZR => "0ull".into(),
        SP => "c->sp".into(),
        _ => format!("c->x[{r}]"),
    }
}
fn w(r: u8) -> String {
    match r {
        ZR => "0u".into(),
        SP => "(u32)c->sp".into(),
        _ => format!("(u32)c->x[{r}]"),
    }
}
fn rv(sf: bool, r: u8) -> String {
    if sf {
        x(r)
    } else {
        w(r)
    }
}
fn setx(r: u8, e: &str) -> String {
    match r {
        ZR => format!("(void)({e});"),
        SP => format!("c->sp = {e};"),
        _ => format!("c->x[{r}] = {e};"),
    }
}
fn setw(r: u8, e: &str) -> String {
    match r {
        ZR => format!("(void)({e});"),
        SP => format!("c->sp = (u32)({e});"),
        _ => format!("c->x[{r}] = (u32)({e});"),
    }
}
fn setr(sf: bool, r: u8, e: &str) -> String {
    if sf {
        setx(r, e)
    } else {
        setw(r, e)
    }
}
fn ty(sf: bool) -> &'static str {
    if sf {
        "u64"
    } else {
        "u32"
    }
}
fn sty(sf: bool) -> &'static str {
    if sf {
        "i64"
    } else {
        "i32"
    }
}
fn bitsz(sf: bool) -> u32 {
    if sf {
        64
    } else {
        32
    }
}

pub fn cond(c: u8) -> &'static str {
    match c {
        0 => "Z",
        1 => "!Z",
        2 => "C",
        3 => "!C",
        4 => "N",
        5 => "!N",
        6 => "V",
        7 => "!V",
        8 => "(C&&!Z)",
        9 => "!(C&&!Z)",
        10 => "(N==V)",
        11 => "(N!=V)",
        12 => "(!Z&&N==V)",
        13 => "!(!Z&&N==V)",
        _ => "1",
    }
}

fn shifted(sf: bool, v: &str, sh: Sh, amt: u8) -> String {
    if amt == 0 && sh != Sh::Ror {
        return v.to_string();
    }
    let t = ty(sf);
    match sh {
        Sh::Lsl => format!("(({t})({v}) << {amt})"),
        Sh::Lsr => format!("(({t})({v}) >> {amt})"),
        Sh::Asr => format!("(({t})(({})({v}) >> {amt}))", sty(sf)),
        Sh::Ror => {
            if amt == 0 {
                v.to_string()
            } else {
                format!("ROR{}(({t})({v}), {amt})", bitsz(sf))
            }
        }
    }
}

fn extended(r: u8, e: Ext, amt: u8) -> String {
    let v = match e {
        Ext::Uxtb => format!("(u64)(u8){}", x(r)),
        Ext::Uxth => format!("(u64)(u16){}", x(r)),
        Ext::Uxtw => format!("(u64)(u32){}", x(r)),
        Ext::Uxtx => x(r),
        Ext::Sxtb => format!("(u64)(i64)(i8){}", x(r)),
        Ext::Sxth => format!("(u64)(i64)(i16){}", x(r)),
        Ext::Sxtw => format!("(u64)(i64)(i32){}", x(r)),
        Ext::Sxtx => x(r),
    };
    if amt == 0 {
        v
    } else {
        format!("({v} << {amt})")
    }
}

/// Where the x86_64 kernel maps its comm page (there is no separate read-only page).
const COMMPAGE_X86: u64 = 0x7fff_ffe0_0000;
/// The arm64 comm page code reaches by absolute address: `orr xd, xzr, #0xfffff0000` then `movk xd, #off`
/// (the read-only page is at 0xfffff4000, the read-write one at 0xfffffc000).
const COMMPAGE_ARM_BASE: u64 = 0xf_ffff_0000;

/// An arm64 comm page field that translated code reads at its fixed address, as the C expression for the address of
/// the same field in the x86_64 process. The arm64 addresses are unmapped there, and the two layouts differ, so each
/// field is mapped by hand (the x86_64 offsets are the ones the 27.3 x86_64 kernel writes). Other constants in that
/// range are plain numbers (ssh and WindowManager use 0xffffffffa, 0xfffffff3c as masks) and stay as they are.
fn commpage_field(addr: u64) -> Option<String> {
    Some(match addr {
        // _COMM_PAGE_MEMORY_PRESSURE, uint32 at +0x30 (arm64) / +0x2c (x86_64): mds
        0xf_ffff_c030 => format!("0x{:x}ull", COMMPAGE_X86 + 0x2c),
        // _COMM_PAGE_ATM_DIAGNOSTIC_CONFIG, uint32 at +0x104 / +0x48: logd, diagnosticd, log
        0xf_ffff_c104 => format!("0x{:x}ull", COMMPAGE_X86 + 0x48),
        // read-only page +0x84, uint32: 0 on retail hardware, and xpcproxy keeps POSIX_SPAWN_DISABLE_ASLR only when it
        // is set. x86_64 has no such field, so it reads a zero
        0xf_ffff_4084 => "(u64)&aot_cp_zero".into(),
        _ => return None,
    })
}

/// After `pc`, up to the next branch or label of unit `u`, does `rd` only ever address memory with offset 0? A field
/// address is the only thing mapped, so a displacement from it (clang shares one base between two fields: `ldr w19,
/// [x8, #0xd4]` from 0xfffffc030) would land on whatever x86_64 keeps that far from the mapped field.
fn plain_loads_only(p: &Program, u: usize, pc: u64, rd: u8) -> bool {
    for k in 1..=64 {
        let a = pc + 4 * k;
        if p.unit_of.get(&a) != Some(&u) || p.units[u].labels.contains(&a) {
            return true;
        }
        let ins = &p.insns[&a].1;
        let mut uses = false;
        ins.reg_uses(&mut |r| uses |= r == rd);
        match *ins {
            Insn::Ld { rt, rn, addr: Addr::Imm { off: 0, mode: Mode::Offset }, .. } if rn == rd => {
                if rt == rd {
                    return true;
                }
            }
            // rd is overwritten
            Insn::Ld { rt, .. } if rt == rd => return true,
            _ if uses => return false,
            _ => {}
        }
        if ins.is_term() {
            return true;
        }
    }
    true
}

/// `movk xd, #imm16` at `pc` in unit `u` finishing a comm page address that `orr xd, xzr, #0xfffff0000` just began (the
/// only way clang builds one): the x86_64 address of that field instead.
pub(crate) fn commpage_ref(p: &Program, u: usize, pc: u64, rd: u8, imm16: u16) -> Option<String> {
    let prev = pc.checked_sub(4)?;
    let &(_, Insn::LogImm { sf: true, op: LogOp::Orr, rd: prd, rn: ZR, imm }) = p.insns.get(&prev)? else { return None };
    if prd != rd || imm != COMMPAGE_ARM_BASE || p.unit_of.get(&prev) != Some(&u) || p.units[u].labels.contains(&pc) {
        return None;
    }
    let field = commpage_field(COMMPAGE_ARM_BASE | imm16 as u64)?;
    if !plain_loads_only(p, u, pc, rd) {
        eprintln!("m27aot: warning: comm page field {:#x} at {pc:#x} is used with an offset, left unmapped", COMMPAGE_ARM_BASE | imm16 as u64);
        return None;
    }
    Some(field)
}

const MEM: [&str; 5] = ["M8", "M16", "M32", "M64", "M128"];
const UT: [&str; 5] = ["u8", "u16", "u32", "u64", "u128"];
const ST: [&str; 4] = ["i8", "i16", "i32", "i64"];

impl<'a> Lifter<'a> {
    pub fn new(m: &'a Macho, p: &'a Program) -> Self {
        Lifter { m, p, used_imports: BTreeSet::new(), unsup: Default::default(), dead_unsup: Default::default(), live: Default::default(), fl: false, refs: Default::default(), noroom: Default::default(), hints: Default::default(), wide: Default::default(), hinted: Default::default() }
    }

    /// The C value of an address `adr`/`add` computes at `pc`, when entries.rs decided it: the stub of an entry that has
    /// no room for a jump, or the plain arm address of a sum on top of one.
    /// What code_ref decided at `pc`: the arm address, and whether it is an entry without room (its stub stands for it).
    pub(crate) fn code_target(&self, pc: u64) -> Option<(u64, bool)> {
        let t = *self.refs.sites.get(&pc)?;
        Some((t, self.noroom.contains(&t)))
    }

    fn code_ref(&self, pc: u64) -> Option<String> {
        let t = *self.refs.sites.get(&pc)?;
        Some(if self.noroom.contains(&t) { format!("(u64)S_{t:x}") } else { self.img(t) })
    }

    /// Flags leave the unit (return, tail call, call): store them for whoever runs next.
    /// `fcmpe` raises invalid for a quiet NaN too: see clif.rs, cmpe
    fn cmpe(&self, e: bool, a: &str, b: &str) -> String {
        if e && self.p.fpflags { format!("{{ extern void aot_x_cmpe(double, double); aot_x_cmpe({a}, {b}); }} ") } else { String::new() }
    }

    fn fsave(&self) -> &'static str {
        if self.fl { "FSAVE; " } else { "" }
    }

    /// Back from a call: the callee may have set them (outlined compares do).
    fn fload(&self) -> &'static str {
        if self.fl { " FLOAD;" } else { "" }
    }

    fn img(&self, a: u64) -> String {
        format!("IMG(0x{:x})", a.wrapping_sub(self.m.base))
    }

    /// Statement that transfers control to `t` as a jump (not a call) from unit `u`.
    fn jump_to(&mut self, u: usize, t: u64, pc: u64) -> String {
        if self.p.unit_of.get(&t) == Some(&u) {
            return format!("goto L_{t:x};");
        }
        if let Some(&(uu, e)) = self.p.entry_of.get(&t) {
            let first = self.p.units[uu].entries[0];
            return format!("{}MUSTTAIL return U_{first:x}(c, {e});", self.fsave());
        }
        format!("aot_bad_branch(c, 0x{pc:x}, 0x{t:x}); return;")
    }

    fn call_to(&mut self, t: u64, pc: u64) -> String {
        if let Some(&(uu, e)) = self.p.entry_of.get(&t) {
            let first = self.p.units[uu].entries[0];
            return format!("{}U_{first:x}(c, {e});{}", self.fsave(), self.fload());
        }
        format!("aot_bad_branch(c, 0x{pc:x}, 0x{t:x});")
    }

    fn mem_addr(&self, rn: u8, addr: Addr, pc: u64) -> (String, String) {
        // returns (address expression stored in `a`, writeback statement)
        match addr {
            Addr::Imm { off, mode: Mode::Offset } => (format!("{} + (u64){}ll", x(rn), off), String::new()),
            Addr::Imm { off, mode: Mode::Pre } => (format!("{} + (u64){}ll", x(rn), off), setx(rn, "a")),
            Addr::Imm { off, mode: Mode::Post } => (x(rn), setx(rn, &format!("a + (u64){off}ll"))),
            Addr::Reg { rm, ext, amt } => (format!("{} + {}", x(rn), extended(rm, ext, amt)), String::new()),
            Addr::Lit { off } => (self.img((pc as i64 + off) as u64), String::new()),
        }
    }

    /// AArch64 keeps NZCV across calls and returns, and compilers rely on it (outlined
    /// compare helpers return with only the flags set). Units that touch the flags pass
    /// them through c->nzcv; units that never do leave it alone, which preserves it.
    pub fn lift_unit(&mut self, u: &Unit, out: &mut String) {
        self.fl = false;
        let unsup = self.unsup.clone();
        let dead = self.dead_unsup.clone();
        self.live = self.live_addrs(u);
        if let Ok(w) = std::env::var("AOT_WHY") {
            if let Ok(x) = u64::from_str_radix(w.trim_start_matches("0x"), 16) {
                if u.addrs.binary_search(&x).is_ok() {
                    eprintln!("why {x:x}: unit entries {:x?} live={}", u.entries, self.live.contains(&x));
                }
            }
        }
        let mut body = String::new();
        self.lift_unit_body(u, &mut body);
        let decl = "  u32 N = 0, Z = 0, C = 0, V = 0; (void)N; (void)Z; (void)C; (void)V;";
        if mentions_flags(&body.replacen(decl, "", 1)) {
            self.fl = true;
            self.unsup = unsup;
            self.dead_unsup = dead;
            body.clear();
            self.lift_unit_body(u, &mut body);
        }
        self.fl = false;
        out.push_str(&body);
    }

    fn lift_unit_body(&mut self, u: &Unit, out: &mut String) {
        let first = u.entries[0];
        let _ = writeln!(out, "void U_{first:x}(cpu_t *restrict c, u32 e) {{");
        let _ = writeln!(out, "  u32 N = 0, Z = 0, C = 0, V = 0; (void)N; (void)Z; (void)C; (void)V;");
        if self.fl {
            let _ = writeln!(out, "  FLOAD;");
        }
        if u.entries.len() > 1 {
            let _ = write!(out, "  switch (e) {{");
            for (k, &s) in u.entries.iter().enumerate() {
                let _ = write!(out, " case {k}: goto L_{s:x};");
            }
            let _ = writeln!(out, " }}");
        }
        // Go: entry AOT_RESUME continues at the return site in CJMP(c) (the runtime's dispatch of a branch to it)
        if let Some(rs) = self.p.resume.get(u.id).filter(|r| !r.is_empty()) {
            let _ = write!(out, "  if (e == AOT_RESUME) {{ switch (CJMP(c) - IMG(0)) {{");
            for &a in rs {
                let _ = write!(out, " case 0x{:x}: goto L_{a:x};", a - self.m.base);
            }
            let _ = writeln!(out, " }} aot_bad_resume(c); return; }}");
        }
        let mut prev: Option<u64> = None;
        for &a in &u.addrs {
            if let Some(pv) = prev {
                if pv + 4 != a {
                    // gap between ranges: previous range must not fall through
                    let _ = writeln!(out, "  aot_fell(c, 0x{pv:x}); return;");
                }
            } else if a != first {
                let _ = writeln!(out, "  goto L_{first:x};");
            }
            if u.labels.contains(&a) {
                let _ = write!(out, "L_{a:x}:");
            }
            let (word, ins) = self.p.insns[&a];
            if probe_pcs().contains(&a) {
                let _ = write!(out, " aot_probe(c, 0x{a:x});");
            }
            let mut body = self.lift_insn(u.id, a, word, &ins);
            if let Some(n) = self.wide.get(&a) {
                body = format!("c->xwords = {n}; {body}");
            }
            let _ = writeln!(out, " {{ {body} }}");
            prev = Some(a);
        }
        if let Some(pv) = prev {
            let (_, ins) = self.p.insns[&pv];
            if !matches!(ins, Insn::B { .. } | Insn::Br { .. } | Insn::Ret { .. }) {
                let _ = writeln!(out, "  aot_fell(c, 0x{pv:x}); return;");
            }
        }
        let _ = writeln!(out, "}}");
    }

    /// Reachability inside a unit: a worklist from the entries and resolved jump-table
    /// targets, following fallthrough and direct branches. An unresolved indirect jump in a
    /// unit with BTI landing pads can only reach those pads; without pads it may reach any
    /// label or adr target.
    pub(crate) fn live_addrs(&self, u: &Unit) -> std::collections::HashSet<u64> {
        let ins_at = |x: &u64| self.p.insns.get(x);
        let mut work: Vec<u64> = u.entries.clone();
        // landing pads are reached from the checks after calls (eh_check)
        work.extend(u.labels.iter().copied().filter(|a| self.p.eh.pads.contains(a)));
        let unresolved = u.addrs.iter().any(|x| matches!(ins_at(x), Some((_, Insn::Br { .. }))) && !self.p.resolved.contains_key(x));
        if unresolved {
            let pads: Vec<u64> =
                u.addrs.iter().copied().filter(|x| matches!(self.p.insns[x].0, 0xd503249f | 0xd50324df)).collect();
            if pads.is_empty() {
                work.extend(u.labels.iter().copied());
                for &x in &u.addrs {
                    if let Insn::Adr { imm, .. } = self.p.insns[&x].1 {
                        work.push((x as i64 + imm) as u64);
                    }
                }
            } else {
                work.extend(pads);
            }
        }
        let mut live = std::collections::HashSet::new();
        while let Some(a) = work.pop() {
            if self.p.unit_of.get(&a) != Some(&u.id) || self.p.data.iter().any(|&(s, e)| a >= s && a < e) || !live.insert(a) {
                continue;
            }
            let Some((_, ins)) = ins_at(&a) else { continue };
            match *ins {
                Insn::B { off } => work.push((a as i64 + off) as u64),
                Insn::Bcond { off, .. } | Insn::Cbz { off, .. } | Insn::Tbz { off, .. } => {
                    work.push((a as i64 + off) as u64);
                    work.push(a + 4);
                }
                Insn::Br { .. } => {
                    if let Some(crate::cfg::Resolved::Table(ts)) = self.p.resolved.get(&a) {
                        work.extend(ts.iter().copied());
                    }
                }
                // udf and brk trap; nothing falls through them in compiled code
                Insn::Ret { .. } | Insn::Eret => {}
                Insn::Exc { kind: crate::decode::ExcKind::Udf | crate::decode::ExcKind::Brk, .. } => {}
                _ => work.push(a + 4),
            }
        }
        live
    }

    pub(crate) fn unsup(&mut self, pc: u64, word: u32, what: &str) -> String {
        if self.live.contains(&pc) {
            *self.unsup.entry(what.to_string()).or_default() += 1;
        } else {
            *self.dead_unsup.entry(what.to_string()).or_default() += 1;
        }
        if std::env::var("AOT_DUMP_UNSUP").is_ok() {
            eprintln!("unsup {pc:x} {word:08x} {what}{}", if self.live.contains(&pc) { "" } else { " dead" });
        }
        format!("aot_unsup(c, 0x{pc:x}, 0x{word:08x}, \"{what}\");")
    }

    /// A call to C++ import `i` at `pc` that passes a result address in x8 (a class returned by
    /// value). arm64 passes that address in x8, x86_64 as a hidden first argument. The mangled
    /// name does not say, so look at the caller: x8 set to a stack or saved-register address in
    /// the same block and not read again before the call means the callee is its only user.
    pub(crate) fn sret_call(&self, u: usize, pc: u64, i: usize) -> bool {
        let name = &self.m.imports[i].name;
        // C++ imports, and plain C imports that go through the generic bridge: C functions that
        // return a struct > 16 bytes also take the result address in x8 (first case:
        // _SLSDisplayGetTiming in WindowManager). Every other bridge kind handles x8 itself.
        if !(name.starts_with("__Z") || crate::bridge::is_generic(name)) || crate::bridge::returns_string(name) {
            return false;
        }
        // Never sret: operator new/delete, the TLV resolver, strlen (Finder false positives where x8
        // was set for some other consumer).
        let n = name.as_str();
        if ["__Zdl", "__Zda", "__Znw", "__Zna"].iter().any(|p| n.starts_with(p)) || n == "__tlv_bootstrap" || n == "_strlen" || n == "__Unwind_Resume" {
            return false;
        }
        let cxx = n.starts_with("__Z");
        let labels = &self.p.units[u].labels;
        let mut a = pc;
        for _ in 0..24 {
            if labels.contains(&a) {
                return false;
            }
            a -= 4;
            let Some(&(word, ref ins)) = self.p.insns.get(&a) else { return false };
            if matches!(
                ins,
                Insn::B { .. } | Insn::Bl { .. } | Insn::Blr { .. } | Insn::Br { .. } | Insn::Ret { .. } | Insn::Bcond { .. } | Insn::Cbz { .. } | Insn::Tbz { .. }
            ) {
                return false;
            }
            let mut w = vec![];
            crate::cfg::writes(ins, &mut w);
            if w.contains(&8) {
                let r = match *ins {
                    // add x8, sp/fp/callee-saved, #imm: a result buffer (WindowManager: add x8, x19, #0xf8)
                    Insn::AddSubImm { sf: true, set: false, rd: 8, rn, .. } => rn == 32 || rn == 29 || (19..=28).contains(&rn), // 32 = sp
                    // a plain register move only for C++ (C false positives: _strlen, __tlv_bootstrap)
                    Insn::LogSh { sf: true, op: crate::decode::LogOp::Orr, inv: false, rd: 8, rn: 31, rm, amt: 0, .. } => {
                        cxx && ((19..=28).contains(&rm) || rm == 0)
                    }
                    _ => false,
                };
                if r && std::env::var_os("M27AOT_SRET_LOG").is_some() {
                    eprintln!("sret {pc:x} {name}");
                }
                return r;
            }
            // any field naming register 8 may be a read of x8
            if [0, 5, 10, 16].iter().any(|&sh| (word >> sh) & 31 == 8) {
                return false;
            }
            if labels.contains(&a) {
                return false;
            }
        }
        false
    }

    /// An unresolved `blr` right after `add x8, sp/fp, #imm` (x8 not otherwise read): the callee
    /// probably returns a struct through x8. The runtime decides per target (aot_icall_sret).
    pub(crate) fn sret_indirect(&self, u: usize, pc: u64) -> bool {
        let labels = &self.p.units[u].labels;
        let mut a = pc;
        for _ in 0..24 {
            if labels.contains(&a) {
                return false;
            }
            a -= 4;
            let Some(&(word, ref ins)) = self.p.insns.get(&a) else { return false };
            if matches!(
                ins,
                Insn::B { .. } | Insn::Bl { .. } | Insn::Blr { .. } | Insn::Br { .. } | Insn::Ret { .. } | Insn::Bcond { .. } | Insn::Cbz { .. } | Insn::Tbz { .. }
            ) {
                return false;
            }
            let mut w = vec![];
            crate::cfg::writes(ins, &mut w);
            if w.contains(&8) {
                let r = matches!(*ins, Insn::AddSubImm { sf: true, set: false, rd: 8, rn: 32 | 29, .. });
                if r && std::env::var_os("M27AOT_SRET_LOG").is_some() {
                    eprintln!("sret-indirect {pc:x}");
                }
                return r;
            }
            if [0, 5, 10, 16].iter().any(|&sh| (word >> sh) & 31 == 8) {
                return false;
            }
        }
        false
    }

    /// The bridge for the call at `pc` when its import is one the generic bridge would handle and the call site shows that
    /// this is not enough.
    fn hinted_call(&mut self, u: usize, pc: u64, i: usize) -> Option<String> {
        self.hinted_bridge(u, pc, i).map(|b| format!("{b}(c);"))
    }

    /// The name of that bridge (both backends).
    pub(crate) fn hinted_bridge(&mut self, u: usize, pc: u64, i: usize) -> Option<String> {
        let name = &self.m.imports[i].name;
        let h = self.hints.get(&pc).copied().unwrap_or_default();
        let plain = matches!(crate::bridge::classify(name), crate::bridge::Kind::Generic);
        let x = crate::bridge::Extra {
            sret: h.sret && crate::bridge::may_sret(name) || self.sret_call(u, pc, i),
            va_list: h.va_list.filter(|_| plain && crate::callsites::named_for_va_list(name)),
        };
        if x == Default::default() {
            return None;
        }
        self.used_imports.insert(i);
        self.hinted.insert((i, x));
        Some(x.bridge(i))
    }

    fn import_call(&mut self, i: usize) -> String {
        // The end of a cleanup: the exception goes on to the next frame. Lifted frames unwind by returning
        // (rt/aot_eh.c), so park it again; the check after the call that got here does the rest.
        if self.m.imports[i].name == "__Unwind_Resume" {
            return "CEXC(c) = c->x[0];".into();
        }
        self.used_imports.insert(i);
        format!("B_{i}(c);")
    }

    /// What follows every call. An exception that reached lifted code is parked in CEXC(c), and the frames
    /// between it and its handler return one by one: the runtime either finds a landing pad for this call
    /// site (x0/x1 hold the exception and the selector, CEXC(c) is clear again) or pops the arm frame.
    fn eh_check(&self, u: usize, pc: u64) -> String {
        if self.p.go {
            return self.go_check(u, pc);
        }
        let s = self.p.eh.site(pc);
        let key = s.key.wrapping_sub(self.m.base);
        match s.pad {
            Some(lp) if self.p.unit_of.get(&lp) == Some(&u) => {
                format!(" if (EXC) {{ if (aot_eh_unwind(c, 0x{key:x})) goto L_{lp:x}; return; }}")
            }
            // bit 0: this site has nothing to land on. For a range with one unwind rule the key is the
            // range start, so the compiler can share the block between the calls of a function.
            _ => format!(" if (EXC) {{ aot_eh_unwind(c, 0x{key:x} | 1); return; }}"),
        }
    }

    /// What follows every call in a Go program: the exception check, a pending jump (CEXC tag AOT_JUMP, set by a
    /// branch to a pc that is not a function start, typically a return site saved in a gobuf) and a return to some
    /// other place than this return site (x30 is the pc `ret` went to). aot_go_after: 1 to land on the pad, 2 to go on
    /// here (the jump's target is this return site), 0 to return (to the caller, which checks the same). The key is
    /// always the call itself: the runtime compares its return site.
    fn go_check(&self, u: usize, pc: u64) -> String {
        let s = self.p.eh.site(pc);
        let key = pc.wrapping_sub(self.m.base);
        let ret = self.img(pc + 4);
        match s.pad {
            Some(lp) if self.p.unit_of.get(&lp) == Some(&u) => format!(
                " if (EXC || c->x[30] != {ret}) {{ int r = aot_go_after(c, 0x{key:x}, {ret}); if (r == 1) goto L_{lp:x}; if (!r) return; }}"
            ),
            _ => format!(" if (EXC || c->x[30] != {ret}) {{ if (!aot_go_after(c, 0x{key:x} | 1, {ret})) return; }}"),
        }
    }

    pub fn lift_insn(&mut self, u: usize, pc: u64, word: u32, ins: &Insn) -> String {
        use Insn::*;
        match *ins {
            Adr { rd, imm } => setx(rd, &self.code_ref(pc).unwrap_or_else(|| self.img((pc as i64 + imm) as u64))),
            Adrp { rd, imm } => setx(rd, &self.img(((pc & !0xfff) as i64 + imm) as u64)),
            AddSubImm { sf, sub, set, rd, rn, imm } => {
                let a = rv(sf, rn);
                if set {
                    let op = if sub { "SUBS" } else { "ADDS" };
                    setr(sf, rd, &format!("{op}{}({a}, {imm}u)", bitsz(sf)))
                } else if let Some(t) = self.code_ref(pc) {
                    setx(rd, &t)
                } else {
                    let o = if sub { '-' } else { '+' };
                    setr(sf, rd, &format!("{a} {o} {imm}u"))
                }
            }
            AddSubSh { sf, sub, set, rd, rn, rm, sh, amt } => {
                let b = shifted(sf, &rv(sf, rm), sh, amt);
                let a = rv(sf, rn);
                if set {
                    let op = if sub { "SUBS" } else { "ADDS" };
                    setr(sf, rd, &format!("{op}{}({a}, {b})", bitsz(sf)))
                } else {
                    let o = if sub { '-' } else { '+' };
                    setr(sf, rd, &format!("{a} {o} {b}"))
                }
            }
            AddSubExt { sf, sub, set, rd, rn, rm, ext, amt } => {
                let b = format!("({})({})", ty(sf), extended(rm, ext, amt));
                let a = rv(sf, rn);
                if set {
                    let op = if sub { "SUBS" } else { "ADDS" };
                    setr(sf, rd, &format!("{op}{}({a}, {b})", bitsz(sf)))
                } else {
                    let o = if sub { '-' } else { '+' };
                    setr(sf, rd, &format!("{a} {o} {b}"))
                }
            }
            AddSubC { sf, sub, set, rd, rn, rm } => {
                let b = if sub { format!("~{}", rv(sf, rm)) } else { rv(sf, rm) };
                let a = rv(sf, rn);
                if set {
                    setr(sf, rd, &format!("ADCS{}({a}, ({})({b}))", bitsz(sf), ty(sf)))
                } else {
                    setr(sf, rd, &format!("{a} + ({})({b}) + C", ty(sf)))
                }
            }
            LogImm { sf, op, rd, rn, imm } => {
                let a = rv(sf, rn);
                let t = ty(sf);
                match op {
                    LogOp::And => setr(sf, rd, &format!("{a} & ({t})0x{imm:x}ull")),
                    LogOp::Orr => setr(sf, rd, &format!("{a} | ({t})0x{imm:x}ull")),
                    LogOp::Eor => setr(sf, rd, &format!("{a} ^ ({t})0x{imm:x}ull")),
                    LogOp::Ands => setr(sf, rd, &format!("LOGS{}({a} & ({t})0x{imm:x}ull)", bitsz(sf))),
                }
            }
            LogSh { sf, op, inv, rd, rn, rm, sh, amt } => {
                let mut b = shifted(sf, &rv(sf, rm), sh, amt);
                let t = ty(sf);
                if inv {
                    b = format!("(({t})~{b})");
                }
                let a = rv(sf, rn);
                match op {
                    LogOp::And => setr(sf, rd, &format!("{a} & {b}")),
                    LogOp::Orr => setr(sf, rd, &format!("{a} | {b}")),
                    LogOp::Eor => setr(sf, rd, &format!("{a} ^ {b}")),
                    LogOp::Ands => setr(sf, rd, &format!("LOGS{}({a} & {b})", bitsz(sf))),
                }
            }
            MovW { sf, kind, rd, imm16, hw } => {
                if sf && kind == 3 && hw == 0 {
                    if let Some(a) = commpage_ref(self.p, u, pc, rd, imm16) {
                        return setx(rd, &a);
                    }
                }
                let sh = hw as u32 * 16;
                let v = (imm16 as u64) << sh;
                match kind {
                    0 => setr(sf, rd, &format!("~0x{v:x}ull")),
                    2 => setr(sf, rd, &format!("0x{v:x}ull")),
                    _ => setr(sf, rd, &format!("({} & ~0x{:x}ull) | 0x{v:x}ull", x(rd), 0xffffu64 << sh)),
                }
            }
            Bfm { sf, op, rd, rn, immr, imms } => self.bfm(sf, op, rd, rn, immr, imms),
            Extr { sf, rd, rn, rm, lsb } => {
                if lsb == 0 {
                    setr(sf, rd, &rv(sf, rm))
                } else if sf {
                    setx(rd, &format!("({} >> {lsb}) | ({} << {})", x(rm), x(rn), 64 - lsb as u32))
                } else {
                    setw(rd, &format!("({} >> {lsb}) | ({} << {})", w(rm), w(rn), 32 - lsb as u32))
                }
            }
            ShV { sf, sh, rd, rn, rm } => {
                let n = bitsz(sf) - 1;
                let amt = format!("({} & {n})", rv(sf, rm));
                let a = rv(sf, rn);
                let t = ty(sf);
                let e = match sh {
                    Sh::Lsl => format!("({t})({a} << {amt})"),
                    Sh::Lsr => format!("({t})({a} >> {amt})"),
                    Sh::Asr => format!("({t})(({})({a}) >> {amt})", sty(sf)),
                    Sh::Ror => format!("ROR{}({a}, {amt})", bitsz(sf)),
                };
                setr(sf, rd, &e)
            }
            Madd { sf, sub, rd, rn, rm, ra } => {
                let o = if sub { '-' } else { '+' };
                setr(sf, rd, &format!("{} {o} {} * {}", rv(sf, ra), rv(sf, rn), rv(sf, rm)))
            }
            Mull { signed, sub, rd, rn, rm, ra } => {
                let o = if sub { '-' } else { '+' };
                let (a, b) = if signed {
                    (format!("(u64)(i64)(i32){}", x(rn)), format!("(u64)(i64)(i32){}", x(rm)))
                } else {
                    (format!("(u64)(u32){}", x(rn)), format!("(u64)(u32){}", x(rm)))
                };
                setx(rd, &format!("{} {o} {a} * {b}", x(ra)))
            }
            Mulh { signed, rd, rn, rm } => {
                if signed {
                    setx(rd, &format!("(u64)(((i128)(i64){} * (i128)(i64){}) >> 64)", x(rn), x(rm)))
                } else {
                    setx(rd, &format!("(u64)(((u128){} * (u128){}) >> 64)", x(rn), x(rm)))
                }
            }
            Div { sf, signed, rd, rn, rm } => {
                let op = if signed { "SDIV" } else { "UDIV" };
                setr(sf, rd, &format!("{op}{}({}, {})", bitsz(sf), rv(sf, rn), rv(sf, rm)))
            }
            Csel { sf, op, rd, rn, rm, cond: cc } => {
                let t = ty(sf);
                let b = match op {
                    0 => rv(sf, rm),
                    1 => format!("({t})({} + 1)", rv(sf, rm)),
                    2 => format!("({t})~{}", rv(sf, rm)),
                    _ => format!("({t})(0 - {})", rv(sf, rm)),
                };
                setr(sf, rd, &format!("{} ? {} : {b}", cond(cc), rv(sf, rn)))
            }
            Ccmp { sf, neg, imm, rn, rm, nzcv, cond: cc } => {
                let b = if imm { format!("{rm}u") } else { rv(sf, rm) };
                let op = if neg { "ADDS" } else { "SUBS" };
                format!(
                    "if ({}) {{ (void){op}{}({}, {b}); }} else {{ N = {}; Z = {}; C = {}; V = {}; }}",
                    cond(cc),
                    bitsz(sf),
                    rv(sf, rn),
                    (nzcv >> 3) & 1,
                    (nzcv >> 2) & 1,
                    (nzcv >> 1) & 1,
                    nzcv & 1
                )
            }
            Clz { sf, rd, rn } => setr(sf, rd, &format!("CLZ{}({})", bitsz(sf), rv(sf, rn))),
            Cls { sf, rd, rn } => setr(sf, rd, &format!("CLS{}({})", bitsz(sf), rv(sf, rn))),
            Rbit { sf, rd, rn } => setr(sf, rd, &format!("__builtin_bitreverse{}({})", bitsz(sf), rv(sf, rn))),
            Rev { sf, rd, rn, sz } => {
                let e = match (sz, sf) {
                    (0, true) => format!("REV16_64({})", x(rn)),
                    (0, false) => format!("REV16_32({})", w(rn)),
                    (1, _) => format!("REV32_64({})", x(rn)),
                    (_, true) => format!("__builtin_bswap64({})", x(rn)),
                    (_, false) => format!("__builtin_bswap32({})", w(rn)),
                };
                setr(sf, rd, &e)
            }
            Crc { c: castagnoli, sz, rd, rn, rm } => {
                setw(rd, &format!("aot_crc32({}, {}, {}, {})", w(rn), x(rm), sz, castagnoli as u8))
            }
            Ld { size, sext, rt, rn, addr } => {
                let (ae, wb) = self.mem_addr(rn, addr, pc);
                let s = size as usize;
                let val = match sext {
                    0 => format!("(u64){}(a)", MEM[s]),
                    2 => format!("(u64)(i64)({}){}(a)", ST[s], MEM[s]),
                    _ => format!("(u64)(u32)(i32)({}){}(a)", ST[s], MEM[s]),
                };
                format!("u64 a = {ae}; u64 v = {val}; {wb} {}", setx(rt, "v"))
            }
            St { size, rt, rn, addr } => {
                let (ae, wb) = self.mem_addr(rn, addr, pc);
                let s = size as usize;
                format!("u64 a = {ae}; {}(a) = ({}){}; {wb}", MEM[s], UT[s], x(rt))
            }
            Ldp { sz, sx, rt, rt2, rn, off, mode } => {
                let (ae, wb) = self.mem_addr(rn, Addr::Imm { off, mode }, pc);
                let s = sz as usize;
                let n = 1u64 << sz;
                let ld = |o: u64| {
                    if sx {
                        format!("(u64)(i64)(i32)M32(a + {o})")
                    } else {
                        format!("(u64){}(a + {o})", MEM[s])
                    }
                };
                format!("u64 a = {ae}; u64 v1 = {}, v2 = {}; {wb} {} {}", ld(0), ld(n), setx(rt, "v1"), setx(rt2, "v2"))
            }
            Stp { sz, rt, rt2, rn, off, mode } => {
                let (ae, wb) = self.mem_addr(rn, Addr::Imm { off, mode }, pc);
                let s = sz as usize;
                let n = 1u64 << sz;
                format!(
                    "u64 a = {ae}; {m}(a) = ({t}){}; {m}(a + {n}) = ({t}){}; {wb}",
                    x(rt),
                    x(rt2),
                    m = MEM[s],
                    t = UT[s]
                )
            }
            Ldex { size, rt, rt2, rn, pair } => {
                if pair {
                    if size == 3 {
                        format!(
                            "u64 a = {}; u128 v = __atomic_load_n((u128 *)a, __ATOMIC_SEQ_CST); c->excl_addr = a; c->excl_val = (u64)v; c->excl_val2 = (u64)(v >> 64); {} {}",
                            x(rn),
                            setx(rt, "(u64)v"),
                            setx(rt2, "(u64)(v >> 64)")
                        )
                    } else {
                        format!(
                            "u64 a = {}; u64 v = __atomic_load_n((u64 *)a, __ATOMIC_SEQ_CST); c->excl_addr = a; c->excl_val = v; {} {}",
                            x(rn),
                            setx(rt, "(u32)v"),
                            setx(rt2, "v >> 32")
                        )
                    }
                } else {
                    let s = size as usize;
                    format!(
                        "u64 a = {}; u64 v = __atomic_load_n(({} *)a, __ATOMIC_SEQ_CST); c->excl_addr = a; c->excl_val = v; {}",
                        x(rn),
                        UT[s],
                        setx(rt, "v")
                    )
                }
            }
            Stex { size, rs, rt, rt2, rn, pair } => {
                if pair {
                    if size == 3 {
                        format!(
                            "u64 a = {}; u128 exp = ((u128)c->excl_val2 << 64) | c->excl_val; u128 nv = ((u128){} << 64) | {}; u32 ok = c->excl_addr == a && __atomic_compare_exchange_n((u128 *)a, &exp, nv, 0, __ATOMIC_SEQ_CST, __ATOMIC_SEQ_CST); c->excl_addr = ~0ull; {}",
                            x(rn),
                            x(rt2),
                            x(rt),
                            setw(rs, "!ok")
                        )
                    } else {
                        format!(
                            "u64 a = {}; u64 exp = c->excl_val; u64 nv = ((u64)(u32){} << 32) | (u32){}; u32 ok = c->excl_addr == a && __atomic_compare_exchange_n((u64 *)a, &exp, nv, 0, __ATOMIC_SEQ_CST, __ATOMIC_SEQ_CST); c->excl_addr = ~0ull; {}",
                            x(rn),
                            x(rt2),
                            x(rt),
                            setw(rs, "!ok")
                        )
                    }
                } else {
                    let t = UT[size as usize];
                    format!(
                        "u64 a = {}; {t} exp = ({t})c->excl_val; u32 ok = c->excl_addr == a && __atomic_compare_exchange_n(({t} *)a, &exp, ({t}){}, 0, __ATOMIC_SEQ_CST, __ATOMIC_SEQ_CST); c->excl_addr = ~0ull; {}",
                        x(rn),
                        x(rt),
                        setw(rs, "!ok")
                    )
                }
            }
            Ldar { size, rt, rn } => {
                let t = UT[size as usize];
                setx(rt, &format!("(u64)__atomic_load_n(({t} *){}, __ATOMIC_ACQUIRE)", x(rn)))
            }
            Stlr { size, rt, rn } => {
                let t = UT[size as usize];
                format!("__atomic_store_n(({t} *){}, ({t}){}, __ATOMIC_RELEASE);", x(rn), x(rt))
            }
            Atomic { op, size, rs, rt, rn } => {
                let t = UT[size as usize];
                let st = ST[size as usize];
                let p = format!("({t} *){}", x(rn));
                let v = format!("({t}){}", x(rs));
                let e = match op {
                    AtomOp::Add => format!("__atomic_fetch_add({p}, {v}, __ATOMIC_SEQ_CST)"),
                    AtomOp::Clr => format!("__atomic_fetch_and({p}, ({t})~{v}, __ATOMIC_SEQ_CST)"),
                    AtomOp::Eor => format!("__atomic_fetch_xor({p}, {v}, __ATOMIC_SEQ_CST)"),
                    AtomOp::Set => format!("__atomic_fetch_or({p}, {v}, __ATOMIC_SEQ_CST)"),
                    AtomOp::Swp => format!("__atomic_exchange_n({p}, {v}, __ATOMIC_SEQ_CST)"),
                    AtomOp::Smax => format!("({t})AOT_AMAX({st}, ({st} *){}, ({st}){v}, >)", x(rn)),
                    AtomOp::Smin => format!("({t})AOT_AMAX({st}, ({st} *){}, ({st}){v}, <)", x(rn)),
                    AtomOp::Umax => format!("AOT_AMAX({t}, {p}, {v}, >)"),
                    AtomOp::Umin => format!("AOT_AMAX({t}, {p}, {v}, <)"),
                };
                format!("u64 old = (u64){e}; {}", setx(rt, "old"))
            }
            Cas { size, rs, rt, rn } => {
                let t = UT[size as usize];
                format!(
                    "{t} exp = ({t}){}; __atomic_compare_exchange_n(({t} *){}, &exp, ({t}){}, 0, __ATOMIC_SEQ_CST, __ATOMIC_SEQ_CST); {}",
                    x(rs),
                    x(rn),
                    x(rt),
                    setx(rs, "(u64)exp")
                )
            }
            Casp { size, rs, rt, rn } => {
                if size == 3 {
                    format!(
                        "u128 exp = ((u128){} << 64) | {}; u128 nv = ((u128){} << 64) | {}; __atomic_compare_exchange_n((u128 *){}, &exp, nv, 0, __ATOMIC_SEQ_CST, __ATOMIC_SEQ_CST); {} {}",
                        x(rs + 1),
                        x(rs),
                        x(rt + 1),
                        x(rt),
                        x(rn),
                        setx(rs, "(u64)exp"),
                        setx(rs + 1, "(u64)(exp >> 64)")
                    )
                } else {
                    format!(
                        "u64 exp = ((u64)(u32){} << 32) | (u32){}; u64 nv = ((u64)(u32){} << 32) | (u32){}; __atomic_compare_exchange_n((u64 *){}, &exp, nv, 0, __ATOMIC_SEQ_CST, __ATOMIC_SEQ_CST); {} {}",
                        x(rs + 1),
                        x(rs),
                        x(rt + 1),
                        x(rt),
                        x(rn),
                        setw(rs, "exp"),
                        setw(rs + 1, "exp >> 32")
                    )
                }
            }
            Prfm => String::new(),
            B { off } => {
                let t = (pc as i64 + off) as u64;
                match self.p.stub_import(t).filter(|_| self.hints.contains_key(&pc)).and_then(|i| self.hinted_call(u, pc, i)) {
                    Some(b) => format!("{}{b} return;", self.fsave()),
                    None => self.jump_to(u, t, pc),
                }
            }
            Bl { off } => {
                let t = (pc as i64 + off) as u64;
                let call = match self.p.stub_import(t).and_then(|i| self.hinted_call(u, pc, i)) {
                    Some(b) => format!("{}{b}{}", self.fsave(), self.fload()),
                    None => self.call_to(t, pc),
                };
                format!("c->x[30] = {}; {call}{}", self.img(pc + 4), self.eh_check(u, pc))
            }
            Bcond { cond: cc, off } => {
                let t = (pc as i64 + off) as u64;
                format!("if ({}) {{ {} }}", cond(cc), self.jump_to(u, t, pc))
            }
            Cbz { sf, nz, rt, off } => {
                let t = (pc as i64 + off) as u64;
                let o = if nz { "!=" } else { "==" };
                format!("if ({} {o} 0) {{ {} }}", rv(sf, rt), self.jump_to(u, t, pc))
            }
            Tbz { nz, rt, bit, off } => {
                let t = (pc as i64 + off) as u64;
                let o = if nz { "!=" } else { "==" };
                format!("if ((({} >> {bit}) & 1) {o} 0) {{ {} }}", x(rt), self.jump_to(u, t, pc))
            }
            Br { rn } => match self.p.resolved.get(&pc).cloned() {
                Some(Resolved::Import(i)) => format!("{}{} return;", self.fsave(), self.import_call(i)),
                Some(Resolved::Table(ts)) => {
                    let mut s = format!("u64 t = {} - {}; switch (t) {{", x(rn), self.img(self.m.base));
                    for t in ts {
                        if self.p.unit_of.get(&t) == Some(&u) {
                            let _ = write!(s, " case 0x{:x}: goto L_{t:x};", t - self.m.base);
                        }
                    }
                    let _ = write!(s, " }} {}aot_icall(c, {}); return;", self.fsave(), x(rn));
                    s
                }
                None => format!("{}aot_icall(c, {}); return;", self.fsave(), x(rn)),
            },
            Blr { rn } => {
                let call = match self.p.resolved.get(&pc).cloned() {
                    Some(Resolved::Import(i)) => self.hinted_call(u, pc, i).unwrap_or_else(|| self.import_call(i)),
                    _ if self.sret_indirect(u, pc) => format!("aot_icall_sret(c, t);"),
                    _ => format!("aot_icall(c, t);"),
                };
                format!("u64 t = {}; c->x[30] = {}; {}{call}{}{}", x(rn), self.img(pc + 4), self.fsave(), self.fload(), self.eh_check(u, pc))
            }
            // Go programs: `ret xN`, N != 30, is a jump to xN that keeps x30 (Go's tail calls; clif.rs has more)
            Ret { rn } if rn != 30 && self.p.go => format!("{}aot_icall(c, {}); return;", self.fsave(), x(rn)),
            Ret { .. } => format!("{}return;", self.fsave()),
            Eret => self.unsup(pc, word, "eret"),
            Hint { .. } => String::new(),
            Pac { zero: None } => String::new(),
            Pac { zero: Some(rd) } => {
                // PACGA: only needs to be deterministic.
                let rn = ((word >> 5) & 31) as u8;
                let rm = ((word >> 16) & 31) as u8;
                let rnv = if rn == 31 { "c->sp".to_string() } else { x(rn) };
                setx(rd, &format!("aot_pacga({rnv}, {})", x(rm)))
            }
            Barrier { kind, .. } => match kind {
                BarKind::Dmb | BarKind::Dsb => "__atomic_thread_fence(__ATOMIC_SEQ_CST);".into(),
                BarKind::Isb => String::new(),
                BarKind::Clrex => "c->excl_addr = ~0ull;".into(),
            },
            Mrs { rt, id } => self.mrs(pc, word, rt, id),
            Msr { rt, id } => self.msr(pc, word, rt, id),
            MsrImm { .. } => String::new(),
            Sys { l, op1, crn, crm, op2, rt } => {
                if !l && op1 == 3 && crn == 7 && crm == 4 && op2 == 1 {
                    // DC ZVA
                    format!("aot_dczva({});", x(rt))
                } else if !l && crn == 7 {
                    // other cache maintenance: no-op
                    String::new()
                } else {
                    self.unsup(pc, word, "sys")
                }
            }
            Exc { kind, imm } => match kind {
                ExcKind::Svc => "C = aot_svc(c);".into(),
                ExcKind::Brk => format!("aot_brk(c, 0x{pc:x}, {imm}); return;"),
                ExcKind::Udf => format!("aot_brk(c, 0x{pc:x}, 0x10000 | {imm}); return;"),
                _ => self.unsup(pc, word, "exc"),
            },
            VLd { size, rt, rn, addr } => {
                let (ae, wb) = self.mem_addr(rn, addr, pc);
                let s = size as usize;
                format!("u64 a = {ae}; u128 v = (u128){}(a); {wb} c->v[{rt}].q = v;", MEM[s])
            }
            VSt { size, rt, rn, addr } => {
                let (ae, wb) = self.mem_addr(rn, addr, pc);
                let s = size as usize;
                format!("u64 a = {ae}; {}(a) = ({})c->v[{rt}].q; {wb}", MEM[s], UT[s])
            }
            VLdp { sz, rt, rt2, rn, off, mode } => {
                let (ae, wb) = self.mem_addr(rn, Addr::Imm { off, mode }, pc);
                let s = sz as usize;
                let n = 1u64 << sz;
                format!(
                    "u64 a = {ae}; u128 v1 = (u128){m}(a), v2 = (u128){m}(a + {n}); {wb} c->v[{rt}].q = v1; c->v[{rt2}].q = v2;",
                    m = MEM[s]
                )
            }
            VStp { sz, rt, rt2, rn, off, mode } => {
                let (ae, wb) = self.mem_addr(rn, Addr::Imm { off, mode }, pc);
                let s = sz as usize;
                let n = 1u64 << sz;
                format!(
                    "u64 a = {ae}; {m}(a) = ({t})c->v[{rt}].q; {m}(a + {n}) = ({t})c->v[{rt2}].q; {wb}",
                    m = MEM[s],
                    t = UT[s]
                )
            }
            VOrrI { q, bic, rd, imm } => {
                let (o, v) = if bic { ("&", !imm) } else { ("|", imm) };
                let hi = if q { format!("c->v[{rd}].d[1] {o}= 0x{v:x}ull;") } else { format!("c->v[{rd}].d[1] = 0;") };
                format!("c->v[{rd}].d[0] {o}= 0x{v:x}ull; {hi}")
            }
            VMulE { op, size, q, rd, rn, rm, idx } => {
                let s = size as usize;
                let (t, fl) = (["u8", "u16", "u32", "u64"][s], ["b", "h", "s", "d"][s]);
                let n = (if q { 16 } else { 8 }) >> size;
                let p = format!("(u64)c->v[{rn}].{fl}[i] * (u64)e");
                let e = match op {
                    IOp::Mla => format!("c->v[{rd}].{fl}[i] + {p}"),
                    IOp::Mls => format!("c->v[{rd}].{fl}[i] - {p}"),
                    _ => p,
                };
                format!("{t} e = c->v[{rm}].{fl}[{idx}]; v128 r; r.q = 0; for (int i = 0; i < {n}; i++) r.{fl}[i] = ({t})({e}); c->v[{rd}].q = r.q;")
            }
            Movi { q, rd, imm } => {
                if q {
                    format!("c->v[{rd}].d[0] = 0x{imm:x}ull; c->v[{rd}].d[1] = 0x{imm:x}ull;")
                } else {
                    format!("c->v[{rd}].d[0] = 0x{imm:x}ull; c->v[{rd}].d[1] = 0;")
                }
            }
            FmovI { ftype, rd, imm } => {
                if ftype == 3 {
                    format!("c->v[{rd}].q = (u16)0x{imm:x}u;")
                } else if ftype == 0 {
                    format!("c->v[{rd}].q = (u32)0x{imm:x}u;")
                } else {
                    format!("c->v[{rd}].q = 0x{imm:x}ull;")
                }
            }
            FmovR { ftype, rd, rn } => {
                if ftype == 3 {
                    format!("c->v[{rd}].q = c->v[{rn}].h[0];")
                } else if ftype == 0 {
                    format!("c->v[{rd}].q = c->v[{rn}].s[0];")
                } else {
                    format!("c->v[{rd}].q = c->v[{rn}].d[0];")
                }
            }
            FmovToG { sf, ftype, top, rd, rn } => {
                if ftype == 3 {
                    setr(sf, rd, &format!("c->v[{rn}].h[0]"))
                } else if top {
                    setx(rd, &format!("c->v[{rn}].d[1]"))
                } else if ftype == 0 || !sf {
                    setw(rd, &format!("c->v[{rn}].s[0]"))
                } else {
                    setx(rd, &format!("c->v[{rn}].d[0]"))
                }
            }
            FmovFromG { sf, ftype, top, rd, rn } => {
                if ftype == 3 {
                    format!("c->v[{rd}].q = (u16){};", w(rn))
                } else if top {
                    format!("c->v[{rd}].d[1] = {};", x(rn))
                } else if ftype == 0 || !sf {
                    format!("c->v[{rd}].q = {};", w(rn))
                } else {
                    format!("c->v[{rd}].q = {};", x(rn))
                }
            }
            Fp1 { ftype, op, rd, rn } => {
                let (get, set) = fpacc(ftype);
                let a = format!("c->v[{rn}].{get}[0]");
                let e = match op {
                    1 => format!("__builtin_fabs{}({a})", fsuf(ftype)),
                    2 => format!("-{a}"),
                    3 => format!("__builtin_sqrt{}({a})", fsuf(ftype)),
                    8 => format!("__builtin_roundeven{}({a})", fsuf(ftype)),
                    9 => format!("__builtin_ceil{}({a})", fsuf(ftype)),
                    10 => format!("__builtin_floor{}({a})", fsuf(ftype)),
                    11 => format!("__builtin_trunc{}({a})", fsuf(ftype)),
                    12 => format!("ROUNDA{}({a})", fsuf(ftype)),
                    14 | 15 => format!("__builtin_rint{}({a})", fsuf(ftype)),
                    _ => return self.unsup(pc, word, "fp1"),
                };
                format!("{set}({rd}, {e});")
            }
            Fp2 { ftype, op, rd, rn, rm } => {
                let (get, set) = fpacc(ftype);
                let a = format!("c->v[{rn}].{get}[0]");
                let b = format!("c->v[{rm}].{get}[0]");
                let f = fsuf(ftype);
                let e = match op {
                    0 => format!("{a} * {b}"),
                    1 => format!("{a} / {b}"),
                    2 => format!("{a} + {b}"),
                    3 => format!("{a} - {b}"),
                    4 => format!("FMAX{f}({a}, {b})"),
                    5 => format!("FMIN{f}({a}, {b})"),
                    6 => format!("FMAXNM{f}({a}, {b})"),
                    7 => format!("FMINNM{f}({a}, {b})"),
                    8 => format!("-({a} * {b})"),
                    _ => return self.unsup(pc, word, "fp2"),
                };
                format!("{set}({rd}, {e});")
            }
            Fp3 { ftype, op, rd, rn, rm, ra } => {
                let (get, set) = fpacc(ftype);
                let a = format!("c->v[{rn}].{get}[0]");
                let b = format!("c->v[{rm}].{get}[0]");
                let acc = format!("c->v[{ra}].{get}[0]");
                let f = fsuf(ftype);
                let e = match op {
                    0 => format!("__builtin_fma{f}({a}, {b}, {acc})"),
                    1 => format!("__builtin_fma{f}(-{a}, {b}, {acc})"),
                    2 => format!("__builtin_fma{f}(-{a}, {b}, -{acc})"),
                    _ => format!("__builtin_fma{f}({a}, {b}, -{acc})"),
                };
                format!("{set}({rd}, {e});")
            }
            Fcmp { ftype: 3, rn, rm, zero, e } => {
                let b = if zero { "0.0".to_string() } else { format!("H2F(c->v[{rm}].h[0])") };
                let pre = self.cmpe(e, &format!("H2F(c->v[{rn}].h[0])"), &b);
                format!("{pre}FCMP(H2F(c->v[{rn}].h[0]), {b});")
            }
            Fcsel { ftype: 3, rd, rn, rm, cond: cc } => {
                format!("c->v[{rd}].q = (u16)({} ? c->v[{rn}].h[0] : c->v[{rm}].h[0]);", cond(cc))
            }
            Fcmp { ftype, rn, rm, zero, e } => {
                let (get, _) = fpacc(ftype);
                let b = if zero { "0.0".to_string() } else { format!("c->v[{rm}].{get}[0]") };
                let pre = self.cmpe(e, &format!("c->v[{rn}].{get}[0]"), &b);
                format!("{pre}FCMP(c->v[{rn}].{get}[0], {b});")
            }
            Fcsel { ftype, rd, rn, rm, cond: cc } => {
                let (get, set) = fpacc(ftype);
                format!("{set}({rd}, {} ? c->v[{rn}].{get}[0] : c->v[{rm}].{get}[0]);", cond(cc))
            }
            Fcvt { from, to, rd, rn } => {
                if from == 3 {
                    let (_, set) = fpacc(to);
                    format!("{set}({rd}, H2F(c->v[{rn}].h[0]));")
                } else if to == 3 {
                    let (get, _) = fpacc(from);
                    format!("c->v[{rd}].q = (u128)D2H((double)c->v[{rn}].{get}[0]);")
                } else {
                    let (get, _) = fpacc(from);
                    let (_, set) = fpacc(to);
                    format!("{set}({rd}, c->v[{rn}].{get}[0]);")
                }
            }
            CvtFI { rd, rn, mode: 5, .. } => {
                let (get, _) = fpacc(1);
                format!("{{ extern u64 aot_x_jcvt(double); u64 r = aot_x_jcvt(c->v[{rn}].{get}[0]); {} N = C = V = 0; Z = r >> 32; }}", setr(false, rd, "(u32)r"))
            }
            CvtFI { sf, ftype, rd, rn, signed, mode, fbits } => {
                let (get, _) = fpacc(ftype);
                let src = if ftype == 3 { format!("H2F(c->v[{rn}].h[0])") } else { format!("(double)c->v[{rn}].{get}[0]") };
                let f = format!("FCVTZ{}{}", if signed { "S" } else { "U" }, bitsz(sf));
                let mut e = src;
                if fbits != 0 {
                    e = format!("{e} * 0x1p{fbits}");
                }
                let rnd = ["__builtin_roundeven", "__builtin_ceil", "__builtin_floor", "", "ROUNDA"][mode as usize];
                if mode != 3 {
                    e = format!("{rnd}({e})");
                }
                setr(sf, rd, &format!("{f}({e})"))
            }
            CvtIF { sf, ftype: 3, rd, rn, signed, fbits } => {
                // through double: exact for anything that does not overflow half precision
                let src = if signed { format!("({})({})", sty(sf), rv(sf, rn)) } else { rv(sf, rn) };
                format!("c->v[{rd}].q = D2H((double){src} / 0x1p{fbits});")
            }
            CvtIF { sf, ftype, rd, rn, signed, fbits } => {
                let (_, set) = fpacc(ftype);
                let ct = if ftype == 0 { "float" } else { "double" };
                let src = if signed { format!("({})({})", sty(sf), rv(sf, rn)) } else { rv(sf, rn) };
                if fbits != 0 {
                    format!("{set}({rd}, ({ct}){src} / ({ct})0x1p{fbits});")
                } else {
                    format!("{set}({rd}, ({ct}){src});")
                }
            }
            Fccmp { ftype, rn, rm, cond: cc, nzcv, e } => {
                let (get, _) = fpacc(ftype);
                let v = |r: u8| if ftype == 3 { format!("H2F(c->v[{r}].h[0])") } else { format!("c->v[{r}].{get}[0]") };
                format!(
                    "if ({}) {{ {}FCMP({}, {}); }} else {{ N = {}; Z = {}; C = {}; V = {}; }}",
                    cond(cc),
                    self.cmpe(e, &v(rn), &v(rm)),
                    v(rn),
                    v(rm),
                    (nzcv >> 3) & 1,
                    (nzcv >> 2) & 1,
                    (nzcv >> 1) & 1,
                    nzcv & 1
                )
            }
            VFp { op, sz, n, rd, rn, rm, idx } => {
                let fa = if sz == 0 { "f" } else { "df" };
                let ia = if sz == 0 { "s" } else { "d" };
                let (ft, it, st) = if sz == 0 { ("float", "u32", "i32") } else { ("double", "u64", "i64") };
                let f = fsuf(sz);
                let bits = if sz == 0 { 32 } else { 64 };
                let a = format!("c->v[{rn}].{fa}[i]");
                let b = if idx == 255 { format!("c->v[{rm}].{fa}[i]") } else { format!("c->v[{rm}].{fa}[{idx}]") };
                let acc = format!("c->v[{rd}].{fa}[i]");
                // (expression, true if the result is an integer lane)
                let mask = |cmp: String| format!("({it})-({it})({cmp})");
                let (e, int) = match op {
                    FOp::Add => (format!("{a} + {b}"), false),
                    FOp::Sub => (format!("{a} - {b}"), false),
                    FOp::Mul => (format!("{a} * {b}"), false),
                    FOp::Div => (format!("{a} / {b}"), false),
                    FOp::Mla => (format!("__builtin_fma{f}({a}, {b}, {acc})"), false),
                    FOp::Mls => (format!("__builtin_fma{f}(-{a}, {b}, {acc})"), false),
                    FOp::Maxnm => (format!("FMAXNM{f}({a}, {b})"), false),
                    FOp::Minnm => (format!("FMINNM{f}({a}, {b})"), false),
                    FOp::Max => (format!("FMAX{f}({a}, {b})"), false),
                    FOp::Min => (format!("FMIN{f}({a}, {b})"), false),
                    FOp::Abd => (format!("__builtin_fabs{f}({a} - {b})"), false),
                    FOp::Abs => (format!("__builtin_fabs{f}({a})"), false),
                    FOp::Neg => (format!("-{a}"), false),
                    FOp::FrintN => (format!("__builtin_roundeven{f}({a})"), false),
                    FOp::FrintP => (format!("__builtin_ceil{f}({a})"), false),
                    FOp::FrintM => (format!("__builtin_floor{f}({a})"), false),
                    FOp::FrintZ => (format!("__builtin_trunc{f}({a})"), false),
                    FOp::FrintA => (format!("ROUNDA{f}({a})"), false),
                    FOp::FrintX => (format!("__builtin_rint{f}({a})"), false),
                    FOp::Sqrt => (format!("__builtin_sqrt{f}({a})"), false),
                    FOp::Eq => (mask(format!("{a} == {b}")), true),
                    FOp::Gt => (mask(format!("{a} > {b}")), true),
                    FOp::Ge => (mask(format!("{a} >= {b}")), true),
                    FOp::Eqz => (mask(format!("{a} == 0")), true),
                    FOp::Gtz => (mask(format!("{a} > 0")), true),
                    FOp::Gez => (mask(format!("{a} >= 0")), true),
                    FOp::Ltz => (mask(format!("{a} < 0")), true),
                    FOp::Lez => (mask(format!("{a} <= 0")), true),
                    FOp::Cvtzs => (format!("FCVTZS{bits}((double){a})"), true),
                    FOp::Cvtzu => (format!("FCVTZU{bits}((double){a})"), true),
                    FOp::Scvtf => (format!("({ft})({st})c->v[{rn}].{ia}[i]"), false),
                    FOp::Ucvtf => (format!("({ft})c->v[{rn}].{ia}[i]"), false),
                    FOp::Recpe => (format!("FRECPE{bits}(c->v[{rn}].{ia}[i])"), true),
                    FOp::Rsqrte => (format!("FRSQRTE{bits}(c->v[{rn}].{ia}[i])"), true),
                    FOp::Recps => (format!("FRECPS{f}({a}, {b})"), false),
                    FOp::Rsqrts => (format!("FRSQRTS{f}({a}, {b})"), false),
                };
                let lane = if int { ia } else { fa };
                format!("v128 r; r.q = 0; for (int i = 0; i < {n}; i++) r.{lane}[i] = {e}; c->v[{rd}].q = r.q;")
            }
            VInt { op, size, q, rd, rn, rm } => {
                let s = size as usize;
                let (t, st, fl) = (["u8", "u16", "u32", "u64"][s], ["i8", "i16", "i32", "i64"][s], ["b", "h", "s", "d"][s]);
                let n = (if q { 16 } else { 8 }) >> size;
                let bw = 8 << size;
                let a = format!("c->v[{rn}].{fl}[i]");
                let b = format!("c->v[{rm}].{fl}[i]");
                let mask = |cmp: String| format!("({t})-({t})({cmp})");
                let e = match op {
                    IOp::Cmeq => mask(format!("{a} == {b}")),
                    IOp::Cmtst => mask(format!("({a} & {b}) != 0")),
                    IOp::Cmgt => mask(format!("({st}){a} > ({st}){b}")),
                    IOp::Cmge => mask(format!("({st}){a} >= ({st}){b}")),
                    IOp::Cmhi => mask(format!("{a} > {b}")),
                    IOp::Cmhs => mask(format!("{a} >= {b}")),
                    IOp::Eqz => mask(format!("{a} == 0")),
                    IOp::Gtz => mask(format!("({st}){a} > 0")),
                    IOp::Gez => mask(format!("({st}){a} >= 0")),
                    IOp::Ltz => mask(format!("({st}){a} < 0")),
                    IOp::Lez => mask(format!("({st}){a} <= 0")),
                    IOp::Neg => format!("({t})(0 - {a})"),
                    IOp::Abs => format!("({t})(({st}){a} < 0 ? ({t})(0 - {a}) : {a})"),
                    IOp::Not => format!("({t})~{a}"),
                    IOp::Mul => format!("({t})((u64){a} * (u64){b})"),
                    IOp::Add => format!("({t})({a} + {b})"),
                    IOp::Cnt => format!("({t})__builtin_popcount({a})"),
                    IOp::Uqadd => format!("({t})((u128){a} + {b} > (u128)({t})~({t})0 ? ({t})~({t})0 : {a} + {b})"),
                    IOp::Uqsub => format!("({t})({a} > {b} ? {a} - {b} : 0)"),
                    IOp::Sqadd | IOp::Sqsub => {
                        let pm = if op == IOp::Sqadd { "+" } else { "-" };
                        let (mx, mn) = (format!("(i128)(({t})~({t})0 >> 1)"), format!("(-(i128)(({t})~({t})0 >> 1) - 1)"));
                        format!("({t})({{ i128 v = (i128)({st}){a} {pm} (i128)({st}){b}; v > {mx} ? {mx} : v < {mn} ? {mn} : v; }})")
                    }
                    IOp::Sabd => format!("({t})(({st}){a} > ({st}){b} ? {a} - {b} : {b} - {a})"),
                    IOp::Uabd => format!("({t})({a} > {b} ? {a} - {b} : {b} - {a})"),
                    IOp::Saba => format!("({t})(c->v[{rd}].{fl}[i] + (({st}){a} > ({st}){b} ? {a} - {b} : {b} - {a}))"),
                    IOp::Uaba => format!("({t})(c->v[{rd}].{fl}[i] + ({a} > {b} ? {a} - {b} : {b} - {a}))"),
                    IOp::Smax => format!("(({st}){a} > ({st}){b} ? {a} : {b})"),
                    IOp::Umax => format!("({a} > {b} ? {a} : {b})"),
                    IOp::Smin => format!("(({st}){a} < ({st}){b} ? {a} : {b})"),
                    IOp::Umin => format!("({a} < {b} ? {a} : {b})"),
                    IOp::Sub => format!("({t})({a} - {b})"),
                    IOp::Mla => format!("({t})(c->v[{rd}].{fl}[i] + (u64){a} * (u64){b})"),
                    IOp::Mls => format!("({t})(c->v[{rd}].{fl}[i] - (u64){a} * (u64){b})"),
                    IOp::Ushl => format!("sh >= 0 ? (sh >= {bw} ? ({t})0 : ({t})({a} << sh)) : (-sh >= {bw} ? ({t})0 : ({t})({a} >> -sh))"),
                    IOp::Sshl => format!("sh >= 0 ? (sh >= {bw} ? ({t})0 : ({t})({a} << sh)) : ({t})(({st}){a} >> (-sh >= {bw} ? {bw} - 1 : -sh))"),
                };
                let shamt = if matches!(op, IOp::Ushl | IOp::Sshl) { format!("int sh = (i8){b}; ") } else { String::new() };
                format!("v128 r; r.q = 0; for (int i = 0; i < {n}; i++) {{ {shamt}r.{fl}[i] = {e}; }} c->v[{rd}].q = r.q;")
            }
            VPerm { op, size, q, rd, rn, rm } => {
                let fl = ["b", "h", "s", "d"][size as usize];
                let n = (if q { 16usize } else { 8 }) >> size;
                let mut o = String::from("v128 r; r.q = 0;");
                for i in 0..n {
                    let (reg, k) = match op {
                        1 | 5 => {
                            let o = (op == 5) as usize;
                            if i < n / 2 { (rn, 2 * i + o) } else { (rm, 2 * (i - n / 2) + o) }
                        }
                        2 | 6 => {
                            let o = (op == 6) as usize;
                            (if i % 2 == 0 { rn } else { rm }, (i & !1) + o)
                        }
                        _ => {
                            let base = if op == 7 { n / 2 } else { 0 };
                            (if i % 2 == 0 { rn } else { rm }, base + i / 2)
                        }
                    };
                    let _ = write!(o, " r.{fl}[{i}] = c->v[{reg}].{fl}[{k}];");
                }
                format!("{o} c->v[{rd}].q = r.q;")
            }
            VShl { size, q, imm, rd, rn } => {
                let s = size as usize;
                let (t, fl) = (["u8", "u16", "u32", "u64"][s], ["b", "h", "s", "d"][s]);
                let n = (if q { 16 } else { 8 }) >> size;
                format!("v128 r; r.q = 0; for (int i = 0; i < {n}; i++) r.{fl}[i] = ({t})(c->v[{rn}].{fl}[i] << {imm}); c->v[{rd}].q = r.q;")
            }
            Xtn { hi, size, sh, rnd, rd, rn } => {
                let s = size as usize;
                let (dt, df) = (["u8", "u16", "u32"][s], ["b", "h", "s"][s]);
                let sf = ["h", "s", "d"][s];
                let n = 8 >> size;
                let rt = if rnd { "u128" } else { "u64" };
                let ra = if rnd { format!(" + ((u128)1 << {})", sh - 1) } else { String::new() };
                let base = if hi { n } else { 0 };
                let init = if hi { format!("c->v[{rd}].q") } else { "0".into() };
                format!("v128 r; r.q = {init}; for (int i = 0; i < {n}; i++) r.{df}[{base} + i] = ({dt})(({rt})c->v[{rn}].{sf}[i]{ra} >> {sh}); c->v[{rd}].q = r.q;")
            }
            VLong { op, u, hi, size, rd, rn, rm, idx } => {
                let s = size as usize;
                let (st, nt, nf) = (["i8", "i16", "i32"][s], ["u8", "u16", "u32"][s], ["b", "h", "s"][s]);
                let (wt, ws, wf) = (["u16", "u32", "u64"][s], ["i16", "i32", "i64"][s], ["h", "s", "d"][s]);
                let n = 8 >> size;
                let base = if hi { n } else { 0 };
                let bw = 8 << size;
                if op == 4 || op == 6 {
                    // ADDHN/SUBHN (u: RADDHN/RSUBHN): high half of the wide sum or difference
                    let pm = if op == 4 { "+" } else { "-" };
                    let rnd = if u { format!(" + ((u64)1 << {})", bw - 1) } else { String::new() };
                    let init = if hi { format!("c->v[{rd}].q") } else { "0".into() };
                    format!(
                        "v128 r; r.q = {init}; for (int i = 0; i < {n}; i++) r.{nf}[{base} + i] = ({nt})((((u64)c->v[{rn}].{wf}[i] {pm} (u64)c->v[{rm}].{wf}[i]){rnd}) >> {bw}); c->v[{rd}].q = r.q;"
                    )
                } else {
                let ext = |reg: u8, is_m: bool| {
                    let x = if is_m && idx != 255 { format!("c->v[{reg}].{nf}[{idx}]") } else { format!("c->v[{reg}].{nf}[{base} + i]") };
                    if u { format!("(({wt}){x})") } else { format!("(({wt})({ws})({st}){x})") }
                };
                let a = if op == 1 || op == 3 { format!("c->v[{rn}].{wf}[i]") } else { ext(rn, false) };
                let b = ext(rm, true);
                let acc = format!("c->v[{rd}].{wf}[i]");
                let abd = if u { format!("({a} > {b} ? {a} - {b} : {b} - {a})") } else { format!("(({ws}){a} > ({ws}){b} ? {a} - {b} : {b} - {a})") };
                let e = match op {
                    0 | 1 => format!("{a} + {b}"),
                    2 | 3 => format!("{a} - {b}"),
                    5 => format!("{acc} + {abd}"),
                    7 => abd,
                    8 => format!("{acc} + (u64){a} * (u64){b}"),
                    10 => format!("{acc} - (u64){a} * (u64){b}"),
                    _ => format!("(u64){a} * (u64){b}"),
                };
                format!("v128 r; r.q = 0; for (int i = 0; i < {n}; i++) r.{wf}[i] = ({wt})({e}); c->v[{rd}].q = r.q;")
                }
            }
            Shll { signed, hi, size, sh, rd, rn } => {
                let s = size as usize;
                let (st, sf) = (["i8", "i16", "i32"][s], ["b", "h", "s"][s]);
                let (wt, ws, wf) = (["u16", "u32", "u64"][s], ["i16", "i32", "i64"][s], ["h", "s", "d"][s]);
                let n = 8 >> size;
                let base = if hi { n } else { 0 };
                let src = format!("c->v[{rn}].{sf}[{base} + i]");
                let e = if signed { format!("({wt})(({wt})({ws})({st}){src} << {sh})") } else { format!("({wt})(({wt}){src} << {sh})") };
                format!("v128 r; r.q = 0; for (int i = 0; i < {n}; i++) r.{wf}[i] = {e}; c->v[{rd}].q = r.q;")
            }
            VShr { signed, rnd, acc, size, q, sh, rd, rn } => {
                let s = size as usize;
                let (t, st, fl) = (["u8", "u16", "u32", "u64"][s], ["i8", "i16", "i32", "i64"][s], ["b", "h", "s", "d"][s]);
                let n = (if q { 16 } else { 8 }) >> size;
                let (wt, src) = if signed { ("i128", format!("({st})c->v[{rn}].{fl}[i]")) } else { ("u128", format!("c->v[{rn}].{fl}[i]")) };
                let r = if rnd { format!(" + (({wt})1 << {})", sh - 1) } else { String::new() };
                let mut e = format!("({t})((({wt}){src}{r}) >> {sh})");
                if acc {
                    e = format!("({t})(c->v[{rd}].{fl}[i] + {e})");
                }
                format!("v128 r; r.q = 0; for (int i = 0; i < {n}; i++) r.{fl}[i] = {e}; c->v[{rd}].q = r.q;")
            }
            VRev { cbytes, size, q, rd, rn } => {
                let fl = ["b", "h", "s", "d"][size as usize];
                let n = (if q { 16usize } else { 8 }) >> size;
                let per = (cbytes as usize) >> size;
                let mut o = String::from("v128 r; r.q = 0;");
                for i in 0..n {
                    let k = i % per;
                    let _ = write!(o, " r.{fl}[{i}] = c->v[{rn}].{fl}[{}];", i - k + per - 1 - k);
                }
                format!("{o} c->v[{rd}].q = r.q;")
            }
            Fcvtn { hi, rd, rn } => {
                let (init, k) = if hi { (format!("c->v[{rd}].q"), 2) } else { ("0".into(), 0) };
                format!(
                    "float f0 = (float)c->v[{rn}].df[0], f1 = (float)c->v[{rn}].df[1]; v128 r; r.q = {init}; r.f[{k}] = f0; r.f[{}] = f1; c->v[{rd}].q = r.q;",
                    k + 1
                )
            }
            Fcvtl { hi, rd, rn } => {
                let k = if hi { 2 } else { 0 };
                format!(
                    "double d0 = (double)c->v[{rn}].f[{k}], d1 = (double)c->v[{rn}].f[{}]; c->v[{rd}].df[0] = d0; c->v[{rd}].df[1] = d1;",
                    k + 1
                )
            }
            Tbl { q, len, tbx, rd, rn, rm } => {
                let n = if q { 16 } else { 8 };
                let mut o = format!("u8 tab[{}];", 16 * len as u32);
                for k in 0..len {
                    let _ = write!(o, " __builtin_memcpy(tab + {}, &c->v[{}], 16);", 16 * k as u32, (rn + k) % 32);
                }
                let miss = if tbx { format!("c->v[{rd}].b[i]") } else { "0".into() };
                format!("{o} v128 r; r.q = 0; for (int i = 0; i < {n}; i++) {{ u8 x = c->v[{rm}].b[i]; r.b[i] = x < {} ? tab[x] : {miss}; }} c->v[{rd}].q = r.q;", 16 * len as u32)
            }
            VPairI { op, size, q, rd, rn, rm } => {
                let s = size as usize;
                let (t, st, fl) = (["u8", "u16", "u32", "u64"][s], ["i8", "i16", "i32", "i64"][s], ["b", "h", "s", "d"][s]);
                let n = (if q { 16 } else { 8 }) >> size;
                let f = match op {
                    0 => format!("({t})(x + y)"),
                    1 => format!("(({st})x > ({st})y ? x : y)"),
                    2 => "(x > y ? x : y)".to_string(),
                    3 => format!("(({st})x < ({st})y ? x : y)"),
                    _ => "(x < y ? x : y)".to_string(),
                };
                format!("v128 r; r.q = 0; for (int i = 0; i < {n}; i++) {{ int k = 2 * (i % {h}); {t} x = (i < {h} ? c->v[{rn}] : c->v[{rm}]).{fl}[k], y = (i < {h} ? c->v[{rn}] : c->v[{rm}]).{fl}[k + 1]; r.{fl}[i] = {f}; }} c->v[{rd}].q = r.q;", h = n / 2)
            }
            AddLp { u, acc, size, q, rd, rn } => {
                let s = size as usize;
                let (st, nf) = (["i8", "i16", "i32"][s], ["b", "h", "s"][s]);
                let (wt, ws, wf) = (["u16", "u32", "u64"][s], ["i16", "i32", "i64"][s], ["h", "s", "d"][s]);
                let n = (if q { 16 } else { 8 }) >> (size + 1);
                let ext = |k: &str| if u { format!("({wt})c->v[{rn}].{nf}[{k}]") } else { format!("({wt})({ws})({st})c->v[{rn}].{nf}[{k}]") };
                let a = if acc { format!("c->v[{rd}].{wf}[i] + ") } else { String::new() };
                format!("v128 r; r.q = 0; for (int i = 0; i < {n}; i++) r.{wf}[i] = ({wt})({a}{} + {}); c->v[{rd}].q = r.q;", ext("2 * i"), ext("2 * i + 1"))
            }
            Sha3 { op, rd, rn, rm, ra } => {
                let e = |k: u8| match op {
                    0 => format!("c->v[{rn}].d[{k}] ^ c->v[{rm}].d[{k}] ^ c->v[{ra}].d[{k}]"),
                    1 => format!("c->v[{rn}].d[{k}] ^ (c->v[{rm}].d[{k}] & ~c->v[{ra}].d[{k}])"),
                    2 => format!("c->v[{rn}].d[{k}] ^ ((c->v[{rm}].d[{k}] << 1) | (c->v[{rm}].d[{k}] >> 63))"),
                    _ => {
                        let x = format!("(c->v[{rn}].d[{k}] ^ c->v[{rm}].d[{k}])");
                        if ra == 0 { x } else { format!("(({x} >> {ra}) | ({x} << {}))", 64 - ra as u32) }
                    }
                };
                format!("u64 r0 = {}, r1 = {}; c->v[{rd}].d[0] = r0; c->v[{rd}].d[1] = r1;", e(0), e(1))
            }
            Dot { u, q, rd, rn, rm, idx } => {
                let n = if q { 4 } else { 2 };
                let t = if u { "u32" } else { "i32" };
                let et = if u { "u8" } else { "i8" };
                let j = if idx == 255 { "i".to_string() } else { idx.to_string() };
                format!("v128 r; r.q = 0; for (int i = 0; i < {n}; i++) {{ {t} s = 0; for (int k = 0; k < 4; k++) s += ({t})({et})c->v[{rn}].b[4 * i + k] * ({t})({et})c->v[{rm}].b[4 * {j} + k]; r.s[i] = c->v[{rd}].s[i] + (u32)s; }} c->v[{rd}].q = r.q;")
            }
            AddpD { rd, rn } => format!("u64 s = c->v[{rn}].d[0] + c->v[{rn}].d[1]; c->v[{rd}].d[0] = s; c->v[{rd}].d[1] = 0;"),
            FPair { op, sz, rd, rn } => {
                let (get, set) = fpacc(sz);
                let f = fsuf(sz);
                let (a, b) = (format!("c->v[{rn}].{get}[0]"), format!("c->v[{rn}].{get}[1]"));
                let e = match op {
                    0 => format!("{a} + {b}"),
                    1 => format!("FMAXNM{f}({a}, {b})"),
                    2 => format!("FMINNM{f}({a}, {b})"),
                    3 => format!("FMAX{f}({a}, {b})"),
                    _ => format!("FMIN{f}({a}, {b})"),
                };
                format!("{set}({rd}, {e});")
            }
            VInterp { word } => format!("aot_vinterp(c, 0x{word:08x}u);"),
            Crypto { op, rd, rn, rm } => format!("aot_crypto(c, {op}, {rd}, {rn}, {rm});"),
            Across { op, size, q, rd, rn } => {
                let s = size as usize;
                let (t, st, fl) = (["u8", "u16", "u32"][s], ["i8", "i16", "i32"][s], ["b", "h", "s"][s]);
                let n = (if q { 16 } else { 8 }) >> size;
                let lane = format!("c->v[{rn}].{fl}[i]");
                let (ty, step) = match op {
                    0 => (t, format!("if ({lane} > acc) acc = {lane};")),
                    1 => (t, format!("if ({lane} < acc) acc = {lane};")),
                    2 => (st, format!("if (({st}){lane} > acc) acc = ({st}){lane};")),
                    3 => (st, format!("if (({st}){lane} < acc) acc = ({st}){lane};")),
                    5 | 6 => {
                        // SADDLV / UADDLV: the sum is one size wider
                        let (wt, ws) = (["u16", "u32", "u64"][s], ["i16", "i32", "i64"][s]);
                        let ext = if op == 5 { format!("({wt})({ws})({st}){lane}") } else { format!("({wt}){lane}") };
                        return format!("{wt} acc = 0; for (int i = 0; i < {n}; i++) acc = ({wt})(acc + {ext}); c->v[{rd}].q = (u128)acc;");
                    }
                    _ => (t, format!("acc = ({t})(acc + {lane});")),
                };
                format!("{ty} acc = ({ty})c->v[{rn}].{fl}[0]; for (int i = 1; i < {n}; i++) {{ {step} }} c->v[{rd}].q = (u128)({t})acc;")
            }
            VExt { q, imm, rd, rn, rm } => {
                let nb = if q { 16usize } else { 8 };
                let mut o = String::from("v128 r; r.q = 0;");
                for i in 0..nb {
                    let k = imm as usize + i;
                    let (reg, k) = if k < nb { (rn, k) } else { (rm, k - nb) };
                    let _ = write!(o, " r.b[{i}] = c->v[{reg}].b[{k}];");
                }
                format!("{o} c->v[{rd}].q = r.q;")
            }
            InsE { size, di, si, rd, rn } => {
                let fl = ["b", "h", "s", "d"][size as usize];
                format!("c->v[{rd}].{fl}[{di}] = c->v[{rn}].{fl}[{si}];")
            }
            DupS { size, idx, rd, rn } => {
                let fl = ["b", "h", "s", "d"][size as usize];
                format!("c->v[{rd}].q = c->v[{rn}].{fl}[{idx}];")
            }
            LdMul { store, selem, rpt, size, q, rt, rn, wb } => {
                let fl = ["b", "h", "s", "d"][size as usize];
                let eb = 1u32 << size;
                let ne = (if q { 16 } else { 8 }) >> size;
                let total = (selem as u32) * (rpt as u32) * (if q { 16 } else { 8 });
                let wbs = match wb {
                    None => String::new(),
                    Some(31) => setx(rn, &format!("a + {total}")),
                    Some(rm) => setx(rn, &format!("a + {}", x(rm))),
                };
                let nr = selem * rpt;
                let mut o = format!("u64 a = {};", x(rn));
                if !store {
                    let _ = write!(o, " v128 t[{nr}]; for (int k = 0; k < {nr}; k++) t[k].q = 0;");
                }
                for rr in 0..rpt {
                    for s in 0..selem {
                        let k = rr + s;
                        let reg = (rt + k) % 32;
                        let acc = format!("{}(a + ({rr} * {ne} + e) * {sel} * {eb} + {s} * {eb})", MEM[size as usize], sel = selem);
                        if store {
                            let _ = write!(o, " for (int e = 0; e < {ne}; e++) {acc} = c->v[{reg}].{fl}[e];");
                        } else {
                            let _ = write!(o, " for (int e = 0; e < {ne}; e++) t[{k}].{fl}[e] = {acc};");
                        }
                    }
                }
                if !store {
                    for k in 0..nr {
                        let _ = write!(o, " c->v[{}].q = t[{k}].q;", (rt + k) % 32);
                    }
                }
                format!("{o} {wbs}")
            }
            LdRep { selem, size, q, rt, rn, wb } => {
                let fl = ["b", "h", "s", "d"][size as usize];
                let eb = 1u32 << size;
                let ne = (if q { 16 } else { 8 }) >> size;
                let wbs = match wb {
                    None => String::new(),
                    Some(31) => setx(rn, &format!("a + {}", selem as u32 * eb)),
                    Some(rm) => setx(rn, &format!("a + {}", x(rm))),
                };
                let mut o = format!("u64 a = {}; v128 t[{selem}];", x(rn));
                for s in 0..selem {
                    let _ = write!(o, " t[{s}].q = 0; for (int e = 0; e < {ne}; e++) t[{s}].{fl}[e] = {}(a + {});", MEM[size as usize], s as u32 * eb);
                }
                for s in 0..selem {
                    let _ = write!(o, " c->v[{}].q = t[{s}].q;", (rt + s) % 32);
                }
                format!("{o} {wbs}")
            }
            LdLane { store, selem, size, idx, rt, rn, wb } => {
                let s = size as usize;
                let fl = ["b", "h", "s", "d"][s];
                let wbs = match wb {
                    None => String::new(),
                    Some(31) => setx(rn, &format!("a + {}", (selem as u32) << size)),
                    Some(rm) => setx(rn, &format!("a + {}", x(rm))),
                };
                let mut out = format!("u64 a = {};", x(rn));
                for k in 0..selem {
                    let lane = format!("c->v[{}].{fl}[{idx}]", (rt + k) % 32);
                    let mem = format!("{}(a + {})", MEM[s], (k as u32) << size);
                    let _ = if store { write!(out, " {mem} = {lane};") } else { write!(out, " {lane} = {mem};") };
                }
                format!("{out} {wbs}")
            }
            VLog { op, q, rd, rn, rm } => {
                let n = format!("c->v[{rn}].vd");
                let mm = format!("c->v[{rm}].vd");
                let d = format!("c->v[{rd}].vd");
                let e = match op {
                    0 => format!("{n} & {mm}"),
                    1 => format!("{n} & ~{mm}"),
                    2 => format!("{n} | {mm}"),
                    3 => format!("{n} | ~{mm}"),
                    4 => format!("{n} ^ {mm}"),
                    5 => format!("({d} & {n}) | (~{d} & {mm})"),
                    6 => format!("({d} & ~{mm}) | ({n} & {mm})"),
                    _ => format!("({d} & {mm}) | ({n} & ~{mm})"),
                };
                format!("v2u64 r = {e}; c->v[{rd}].vd = r; {}", hi0(q, rd))
            }
            VArith { sub, size, q, rd, rn, rm } => {
                let f = ["vb", "vh", "vs", "vd"][size as usize];
                let o = if sub { '-' } else { '+' };
                format!("c->v[{rd}].{f} = c->v[{rn}].{f} {o} c->v[{rm}].{f}; {}", hi0(q, rd))
            }
            VDupG { q, size, rd, rn } => {
                let f = ["vb", "vh", "vs", "vd"][size as usize];
                let t = ["u8", "u16", "u32", "u64"][size as usize];
                format!("c->v[{rd}].{f} = SPLAT_{t}(({t}){}); {}", x(rn), hi0(q, rd))
            }
            VDupE { q, size, idx, rd, rn } => {
                let t = ["u8", "u16", "u32", "u64"][size as usize];
                let f = ["b", "h", "s", "d"][size as usize];
                let vf = ["vb", "vh", "vs", "vd"][size as usize];
                format!("{t} e = c->v[{rn}].{f}[{idx}]; c->v[{rd}].{vf} = SPLAT_{t}(e); {}", hi0(q, rd))
            }
            Umov { sf, size, idx, rd, rn, signed } => {
                let f = ["b", "h", "s", "d"][size as usize];
                if signed {
                    let st = ["i8", "i16", "i32", "i64"][size as usize];
                    let wt = if sf { "u64" } else { "u32" };
                    let ws = if sf { "i64" } else { "i32" };
                    setr(sf, rd, &format!("({wt})({ws})({st})c->v[{rn}].{f}[{idx}]"))
                } else {
                    setr(sf, rd, &format!("c->v[{rn}].{f}[{idx}]"))
                }
            }
            InsG { size, idx, rd, rn } => {
                let f = ["b", "h", "s", "d"][size as usize];
                let t = ["u8", "u16", "u32", "u64"][size as usize];
                format!("c->v[{rd}].{f}[{idx}] = ({t}){};", x(rn))
            }
            Unsup(name) => self.unsup(pc, word, name),
        }
    }

    fn bfm(&self, sf: bool, op: u8, rd: u8, rn: u8, immr: u8, imms: u8) -> String {
        let ds = bitsz(sf);
        let t = ty(sf);
        let st = sty(sf);
        let r = immr as u32;
        let s = imms as u32;
        let src = rv(sf, rn);
        let mask = |n: u32| -> u64 {
            if n >= 64 {
                !0
            } else {
                (1u64 << n) - 1
            }
        };
        if op == 1 {
            // BFM: insert
            let (width, lsb_src, lsb_dst) = if s >= r { (s - r + 1, r, 0) } else { (s + 1, 0, ds - r) };
            let m = mask(width) << lsb_dst;
            let ins = format!("(((({t})({src} >> {lsb_src})) << {lsb_dst}) & ({t})0x{m:x}ull)");
            return setr(sf, rd, &format!("({} & ({t})~0x{m:x}ull) | {ins}", rv(sf, rd)));
        }
        let signed = op == 0;
        if s >= r {
            // extract bits [s:r] to the bottom
            let width = s - r + 1;
            if signed {
                setr(sf, rd, &format!("({t})((({st})(({t}){src} << {})) >> {})", ds - 1 - s, ds - width))
            } else {
                setr(sf, rd, &format!("(({t}){src} >> {r}) & ({t})0x{:x}ull", mask(width)))
            }
        } else {
            // take bits [s:0] and place them at ds - r
            let width = s + 1;
            let pos = ds - r;
            if signed {
                setr(sf, rd, &format!("({t})((({st})(({t}){src} << {})) >> {})", ds - width, r - s - 1))
            } else {
                setr(sf, rd, &format!("(({t}){src} & ({t})0x{:x}ull) << {pos}", mask(width)))
            }
        }
    }

    fn sysreg(id: u16) -> (u16, u16, u16, u16, u16) {
        let id = id as u32;
        // id = o0:op1:CRn:CRm:op2 (o0 is op0-2)
        (((id >> 14) & 1) as u16 + 2, ((id >> 11) & 7) as u16, ((id >> 7) & 15) as u16, ((id >> 3) & 15) as u16, (id & 7) as u16)
    }

    fn mrs(&mut self, pc: u64, word: u32, rt: u8, id: u16) -> String {
        match Self::sysreg(id) {
            (3, 3, 13, 0, 3) => setx(rt, "aot_tsd_base()"),
            (3, 3, 13, 0, 2) => setx(rt, "c->tpidr"),
            (3, 3, 4, 4, 0) => setx(rt, "aot_fpcr_get(c)"),
            (3, 3, 4, 4, 1) => setx(rt, "aot_fpsr_get(c)"),
            (3, 3, 4, 2, 0) => setx(rt, "((u64)N << 31) | ((u64)Z << 30) | ((u64)C << 29) | ((u64)V << 28)"),
            (3, 3, 14, 0, 1) | (3, 3, 14, 0, 2) | (3, 3, 14, 0, 6) | (3, 3, 14, 0, 5) => setx(rt, "aot_cntvct()"),
            (3, 3, 14, 0, 0) => setx(rt, "aot_cntfrq()"),
            (3, 3, 0, 0, 7) => setx(rt, "4"),
            (3, 0, 0, 0, 5) => setx(rt, "0"),
            (3, 0, 0, 0, 0) => setx(rt, "0x610f0000ull"),
            _ => self.unsup(pc, word, "mrs"),
        }
    }

    fn msr(&mut self, pc: u64, word: u32, rt: u8, id: u16) -> String {
        match Self::sysreg(id) {
            (3, 3, 13, 0, 2) => format!("c->tpidr = {};", x(rt)),
            (3, 3, 4, 4, 0) => format!("aot_fpcr_set(c, {});", x(rt)),
            (3, 3, 4, 4, 1) => format!("aot_fpsr_set(c, {});", x(rt)),
            (3, 3, 4, 2, 0) => format!(
                "N = ({v} >> 31) & 1; Z = ({v} >> 30) & 1; C = ({v} >> 29) & 1; V = ({v} >> 28) & 1;",
                v = x(rt)
            ),
            _ => self.unsup(pc, word, "msr"),
        }
    }
}

fn fpacc(ftype: u8) -> (&'static str, &'static str) {
    if ftype == 0 {
        ("f", "SETS")
    } else {
        ("df", "SETD")
    }
}
fn fsuf(ftype: u8) -> &'static str {
    if ftype == 0 {
        "f"
    } else {
        ""
    }
}
fn hi0(q: bool, rd: u8) -> String {
    if q {
        String::new()
    } else {
        format!("c->v[{rd}].d[1] = 0;")
    }
}

#[cfg(test)]
mod commpage_tests {
    use super::*;
    use crate::decode::decode;

    // clang -arch arm64e: `mov x8, #0xfffff0000; movk x8, #imm; ldr w8, [x8]` (xpcproxy, mds, logd, diagnosticd, log)
    fn orr(rd: u32) -> u32 {
        0xb270_4fe0 | rd
    }
    fn movk(rd: u32, imm: u32) -> u32 {
        0xf280_0000 | imm << 5 | rd
    }
    fn prog(words: &[u32], labels: &[u64]) -> Program {
        let addrs: Vec<u64> = (0..words.len() as u64).map(|i| 0x1000_26f4 + 4 * i).collect();
        Program {
            insns: addrs.iter().zip(words).map(|(&a, &w)| (a, (w, decode(w)))).collect(),
            code: vec![],
            starts: Default::default(),
            units: vec![Unit { id: 0, addrs: addrs.clone(), entries: vec![addrs[0]], labels: labels.iter().copied().collect() }],
            entry_of: Default::default(),
            unit_of: addrs.iter().map(|&a| (a, 0)).collect(),
            resolved: Default::default(),
            tiny: vec![],
            data: vec![],
            eh: Default::default(),
            go: false, fpflags: false,
            resume: vec![],
        }
    }
    fn at(words: &[u32], labels: &[u64], k: usize) -> Option<String> {
        let p = prog(words, labels);
        let a = 0x1000_26f4 + 4 * k as u64;
        match p.insns[&a].1 {
            Insn::MovW { rd, imm16, .. } => commpage_ref(&p, 0, a, rd, imm16),
            i => panic!("not a movw: {i:?}"),
        }
    }

    #[test]
    fn comm_page_fields() {
        // the words xpcproxy has at 0x1000026f4
        assert_eq!(decode(orr(8)), Insn::LogImm { sf: true, op: LogOp::Orr, rd: 8, rn: ZR, imm: COMMPAGE_ARM_BASE });
        // read-only page +0x84: a zero, not the (unmapped) arm64 address 0xfffff4084
        assert_eq!(at(&[orr(8), movk(8, 0x4084)], &[], 1).as_deref(), Some("(u64)&aot_cp_zero"));
        // read-write page: the same fields at the x86_64 comm page's own offsets
        assert_eq!(at(&[orr(8), movk(8, 0xc030)], &[], 1).as_deref(), Some("0x7fffffe0002cull"));
        assert_eq!(at(&[orr(23), movk(23, 0xc104)], &[], 1).as_deref(), Some("0x7fffffe00048ull"));
    }

    #[test]
    fn plain_constants_stay() {
        // ssh and WindowManager build 0xffffffffa and 0xfffffff3c the same way, as masks
        assert_eq!(at(&[orr(22), movk(22, 0xfffa)], &[], 1), None);
        assert_eq!(at(&[orr(26), movk(26, 0xff3c)], &[], 1), None);
        // a field this table does not know keeps its address (the runtime reports the fault)
        assert_eq!(at(&[orr(8), movk(8, 0xc038)], &[], 1), None);
        // another register, a word in between, a branch target on the movk, or no orr at all
        assert_eq!(at(&[orr(8), movk(9, 0xc104)], &[], 1), None);
        assert_eq!(at(&[orr(8), 0xd503_201f, movk(8, 0xc104)], &[], 2), None);
        assert_eq!(at(&[orr(8), movk(8, 0xc104)], &[0x1000_26f8], 1), None);
        assert_eq!(at(&[0xd503_201f, movk(8, 0xc104)], &[], 1), None);
    }

    #[test]
    fn shared_base_stays() {
        let ldr = |rt: u32, rn: u32, off: u32| 0xb940_0000 | (off / 4) << 10 | rn << 5 | rt; // ldr wt, [xn, #off]
        // `ldr w9, [x8]` then `ldr w8, [x8]`: plain loads through the field's own address
        assert_eq!(at(&[orr(8), movk(8, 0xc104), ldr(9, 8, 0), ldr(8, 8, 0)], &[], 1).as_deref(), Some("0x7fffffe00048ull"));
        // clang's `ldr w19, [x8, #0xd4]` (0xfffffc030 + 0xd4 is 0xfffffc104) would read x86_64's own field at +0x100
        assert_eq!(at(&[orr(8), movk(8, 0xc030), ldr(19, 8, 0xd4)], &[], 1), None);
        // a later load that replaces x8 ends the check
        assert_eq!(at(&[orr(8), movk(8, 0xc030), ldr(8, 8, 0), ldr(19, 8, 0xd4)], &[], 1).as_deref(), Some("0x7fffffe0002cull"));
    }
}

#[cfg(test)]
mod eh_tests {
    use super::*;
    use crate::decode::decode;
    use crate::macho::Import;

    const BASE: u64 = 0x1_0000_0000;

    fn macho() -> Macho {
        Macho {
            data: vec![],
            ncmds: 0,
            flags: 0,
            filetype: 2,
            cpusubtype: 0,
            segs: vec![],
            cmds: vec![],
            entryoff: None,
            func_starts: vec![],
            data_in_code: vec![],
            imports: ["_puts", "__Unwind_Resume"].iter().map(|n| Import { name: n.to_string(), lib_ordinal: 1, weak: false }).collect(),
            fixups: Default::default(),
            syms: vec![],
            indirect: vec![],
            undef_names: vec![],
            exports_trie: None,
            encrypted: false,
            base: BASE,
        }
    }

    /// 0x1000: bl 0x1010; 0x1004: bl 0x1010; 0x1008: ret; 0x100c: nop (a landing pad); 0x1010: ret (the callee).
    /// The first call is in a call-site range whose landing pad is 0x100c; `enc` is the unwind encoding.
    fn prog(enc: u32) -> Program {
        let words = [0x9400_0004u32, 0x9400_0003, 0xd65f_03c0, 0xd503_201f, 0xd65f_03c0];
        let a = |k: u64| BASE + 0x1000 + 4 * k;
        let mut eh = crate::eh::EhInfo::default();
        eh.ranges.insert(a(0), (enc, BASE + 0x3000));
        eh.end = a(4);
        eh.sites.insert(a(0), (a(1), a(3)));
        eh.pads.insert(a(3));
        Program {
            insns: words.iter().enumerate().map(|(k, &w)| (a(k as u64), (w, decode(w)))).collect(),
            code: vec![],
            starts: Default::default(),
            units: vec![
                Unit { id: 0, addrs: (0..4).map(a).collect(), entries: vec![a(0)], labels: [a(0), a(3)].into_iter().collect() },
                Unit { id: 1, addrs: vec![a(4)], entries: vec![a(4)], labels: [a(4)].into_iter().collect() },
            ],
            entry_of: [(a(0), (0, 0)), (a(4), (1, 0))].into_iter().collect(),
            unit_of: (0..5).map(|k| (a(k), if k == 4 { 1 } else { 0 })).collect(),
            resolved: Default::default(),
            tiny: vec![],
            data: vec![],
            eh,
            go: false, fpflags: false,
            resume: vec![],
        }
    }

    fn lift(p: &Program, m: &Macho, k: u64) -> String {
        let pc = BASE + 0x1000 + 4 * k;
        let (w, ins) = p.insns[&pc];
        Lifter::new(m, p).lift_insn(0, pc, w, &ins)
    }

    #[test]
    fn every_call_checks_for_a_parked_exception() {
        let m = macho();
        let p = prog(0x5400_0001); // frame-based, with an LSDA
        // in a call-site range with a landing pad: land there if the runtime says so, else return
        assert_eq!(
            lift(&p, &m, 0),
            "c->x[30] = IMG(0x1004); U_100001010(c, 0); if (EXC) { if (aot_eh_unwind(c, 0x1000)) goto L_10000100c; return; }"
        );
        // no pad: pop the frame by the range's rule (bit 0), named by the range start
        assert_eq!(lift(&p, &m, 1), "c->x[30] = IMG(0x1008); U_100001010(c, 0); if (EXC) { aot_eh_unwind(c, 0x1000 | 1); return; }");
        // a DWARF rule depends on the pc, so the call names itself
        let p = prog(0x0300_0040);
        assert_eq!(lift(&p, &m, 1), "c->x[30] = IMG(0x1008); U_100001010(c, 0); if (EXC) { aot_eh_unwind(c, 0x1004 | 1); return; }");
    }

    #[test]
    fn go_programs_check_for_pending_jumps_and_other_returns() {
        // a Go program: after every call also a pending jump (CEXC = AOT_JUMP) and a `ret` to another pc than this
        // return site go to the runtime, which says whether to land, go on here or return; the key is the call
        let m = macho();
        let mut p = prog(0x5400_0001);
        p.go = true;
        assert_eq!(
            lift(&p, &m, 0),
            "c->x[30] = IMG(0x1004); U_100001010(c, 0); if (EXC || c->x[30] != IMG(0x1004)) { int r = aot_go_after(c, 0x1000, IMG(0x1004)); if (r == 1) goto L_10000100c; if (!r) return; }"
        );
        assert_eq!(
            lift(&p, &m, 1),
            "c->x[30] = IMG(0x1008); U_100001010(c, 0); if (EXC || c->x[30] != IMG(0x1008)) { if (!aot_go_after(c, 0x1004 | 1, IMG(0x1008))) return; }"
        );
        // the unit can be entered at its calls' return sites (AOT_RESUME, the site in CJMP)
        p.resume = vec![vec![BASE + 0x1004, BASE + 0x1008], vec![]];
        let mut out = String::new();
        Lifter::new(&m, &p).lift_unit(&p.units[0], &mut out);
        assert!(
            out.contains("if (e == AOT_RESUME) { switch (CJMP(c) - IMG(0)) { case 0x1004: goto L_100001004; case 0x1008: goto L_100001008; } aot_bad_resume(c); return; }"),
            "{out}"
        );
    }

    #[test]
    fn ret_through_another_register_is_a_tail_call() {
        // `ret x1` (0xd65f0020) jumps to x1 and keeps x30: Go's wrapper for a method of an embedded interface. As a
        // plain return it skipped the method (irbis-zen: the caller read its own x2 as the method's error result)
        // (a pending jump when x1 is a return site). Other programs keep a return: dav1d's asm returns with `ret x15`.
        let m = macho();
        let mut p = prog(0x5400_0001);
        let pc = BASE + 0x1000 + 4 * 2;
        p.insns.insert(pc, (0xd65f_0020, decode(0xd65f_0020)));
        assert_eq!(lift(&p, &m, 2), "return;");
        p.go = true;
        assert_eq!(lift(&p, &m, 2), "aot_icall(c, c->x[1]); return;");
        p.insns.insert(pc, (0xd65f_03c0, decode(0xd65f_03c0)));
        assert_eq!(lift(&p, &m, 2), "return;");
    }

    #[test]
    fn landing_pads_are_live() {
        let m = macho();
        let p = prog(0x5400_0001);
        let l = Lifter::new(&m, &p);
        let live = l.live_addrs(&p.units[0]);
        // 0x100c follows a ret and nothing branches to it: only the check after the first call reaches it
        assert!(live.contains(&(BASE + 0x100c)));
    }

    #[test]
    fn unwind_resume_parks_the_exception() {
        let m = macho();
        let p = prog(0x5400_0001);
        let mut l = Lifter::new(&m, &p);
        assert_eq!(l.import_call(0), "B_0(c);");
        assert_eq!(l.import_call(1), "CEXC(c) = c->x[0];");
        // no bridge is generated for it
        assert_eq!(l.used_imports.iter().copied().collect::<Vec<_>>(), [0]);
    }
}
