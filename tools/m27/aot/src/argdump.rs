//! `--dump-stack-args` and `--dump-packed-calls`: where arguments past the registers cross between arm64 and x86_64
//! code. Apple's arm64 packs stack arguments to their natural size; x86_64 gives each one an 8-byte word, and the
//! generic bridges copy words. A packed area at such a crossing needs a signature.
use crate::cfg::{ArgScan, Program};
use crate::decode::{Addr, Insn, Mode, SP};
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
}
