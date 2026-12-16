//! The arm64 binary's exception tables, as far as the lifter needs them: `__unwind_info` (address range ->
//! compact encoding and LSDA) and the call-site tables of the LSDAs in `__gcc_except_tab`.
//!
//! Lifted code does not unwind natively. An exception that reaches it is parked in `CEXC(c)`, and every call
//! is followed by a check that hands a parked exception to the runtime (rt/aot_eh.c), which either lands on
//! the call site's landing pad or pops the arm frame. The lifter therefore needs two things from here: which
//! call sites have a landing pad (it becomes a label the check can jump to), and what to pass the runtime to
//! find the frame's unwind rule. The runtime reads the same tables from the mapped image at run time.

use crate::macho::{uleb, Macho};
use std::collections::{BTreeMap, BTreeSet};

/// UNWIND_ARM64_MODE_MASK and the DWARF mode (the rule is an FDE in `__eh_frame`, and depends on the pc)
const MODE_MASK: u32 = 0x0f00_0000;
const MODE_DWARF: u32 = 0x0300_0000;

#[derive(Default)]
pub struct EhInfo {
    /// range start -> (compact encoding, LSDA address or 0). The linker folds neighbours with one encoding
    /// into a single range, so a start is a function start only where the range has an LSDA or an FDE.
    pub ranges: BTreeMap<u64, (u32, u64)>,
    /// end of the last range (the sentinel index entry)
    pub end: u64,
    /// call-site range start -> (end, landing pad)
    pub sites: BTreeMap<u64, (u64, u64)>,
    /// every landing pad
    pub pads: BTreeSet<u64>,
    /// (address - image base, size) of `__unwind_info` and `__eh_frame`, 0 when absent
    pub unwind_info: (u64, u64),
    pub eh_frame: (u64, u64),
}

/// What the lifter emits after the call at one address.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub struct Site {
    /// the landing pad of this call site
    pub pad: Option<u64>,
    /// the address to give the runtime: the call itself when it must look at the call-site table or at a
    /// pc-dependent rule, else the start of the range (so that one function's checks share their code)
    pub key: u64,
}

struct Rd<'a> {
    m: &'a Macho,
    /// file offset
    p: usize,
}

impl Rd<'_> {
    fn at(m: &Macho, addr: u64) -> Option<Rd<'_>> {
        Some(Rd { m, p: m.off_of(addr)? })
    }
    fn bytes(&mut self, n: usize) -> Option<&[u8]> {
        let s = self.m.data.get(self.p..self.p.checked_add(n)?)?;
        self.p += n;
        Some(s)
    }
    fn u8(&mut self) -> Option<u8> {
        Some(self.bytes(1)?[0])
    }
    fn uleb(&mut self) -> Option<u64> {
        // at most 10 bytes; never past the file
        let end = self.m.data.len().min(self.p + 10);
        if !self.m.data[self.p..end].iter().any(|b| b & 0x80 == 0) {
            return None;
        }
        let (v, p) = uleb(&self.m.data, self.p);
        self.p = p;
        Some(v)
    }
    /// A call-site table field (DW_EH_PE_*: only the unsigned, non-relative forms occur there).
    fn enc(&mut self, enc: u8) -> Option<u64> {
        Some(match enc & 0x0f {
            0x01 => self.uleb()?,
            0x02 => u16::from_le_bytes(self.bytes(2)?.try_into().ok()?) as u64,
            0x03 => u32::from_le_bytes(self.bytes(4)?.try_into().ok()?) as u64,
            0x04 | 0x00 => u64::from_le_bytes(self.bytes(8)?.try_into().ok()?),
            _ => return None,
        })
    }
}

impl EhInfo {
    pub fn parse(m: &Macho) -> EhInfo {
        let mut e = EhInfo::default();
        if let Some(s) = m.sect("__TEXT", "__eh_frame") {
            e.eh_frame = (s.addr - m.base, s.size);
        }
        let Some(s) = m.sect("__TEXT", "__unwind_info") else { return e };
        if e.read_unwind_info(m, s.addr, s.size).is_none() {
            eprintln!("m27aot: warning: __unwind_info does not parse; exceptions will not unwind through this image");
            return EhInfo { eh_frame: e.eh_frame, ..Default::default() };
        }
        e.unwind_info = (s.addr - m.base, s.size);
        let with_lsda: Vec<(u64, u64)> = e.ranges.iter().filter(|(_, v)| v.1 != 0).map(|(&f, v)| (f, v.1)).collect();
        for (func, lsda) in with_lsda {
            let fend = e.ranges.range(func + 1..).next().map(|x| *x.0).unwrap_or(e.end);
            if e.read_lsda(m, func, fend, lsda).is_none() {
                eprintln!("m27aot: warning: LSDA of {func:#x} does not parse");
            }
        }
        e
    }

    fn read_unwind_info(&mut self, m: &Macho, addr: u64, size: u64) -> Option<()> {
        let o = m.off_of(addr)?;
        let u = m.data.get(o..o.checked_add(size as usize)?)?;
        let r32 = |p: usize| Some(u32::from_le_bytes(u.get(p..p + 4)?.try_into().ok()?));
        let r16 = |p: usize| Some(u16::from_le_bytes(u.get(p..p + 2)?.try_into().ok()?));
        if r32(0)? != 1 {
            return None;
        }
        let (ceo, cec) = (r32(4)? as usize, r32(8)? as usize);
        let (io, ic) = (r32(20)? as usize, r32(24)? as usize);
        if ic == 0 {
            return Some(());
        }
        let mut lsda_of: BTreeMap<u32, u32> = BTreeMap::new();
        let (l0, l1) = (r32(io + 8)? as usize, r32(io + 12 * (ic - 1) + 8)? as usize);
        let mut p = l0;
        while p + 8 <= l1 {
            lsda_of.insert(r32(p)?, r32(p + 4)?);
            p += 8;
        }
        let mut add = |this: &mut EhInfo, foff: u32, enc: u32| {
            let lsda = lsda_of.get(&foff).map(|&l| m.base + l as u64).unwrap_or(0);
            this.ranges.insert(m.base + foff as u64, (enc, lsda));
        };
        for i in 0..ic - 1 {
            let (first, pg) = (r32(io + 12 * i)?, r32(io + 12 * i + 4)? as usize);
            if pg == 0 {
                continue;
            }
            match r32(pg)? {
                2 => {
                    let (eo, n) = (r16(pg + 4)? as usize, r16(pg + 6)? as usize);
                    for k in 0..n {
                        add(self, r32(pg + eo + 8 * k)?, r32(pg + eo + 8 * k + 4)?);
                    }
                }
                3 => {
                    let (eo, n) = (r16(pg + 4)? as usize, r16(pg + 6)? as usize);
                    let (po, pc) = (r16(pg + 8)? as usize, r16(pg + 10)? as usize);
                    for k in 0..n {
                        let w = r32(pg + eo + 4 * k)?;
                        let idx = (w >> 24) as usize;
                        let enc = if idx < cec {
                            r32(ceo + 4 * idx)?
                        } else if idx - cec < pc {
                            r32(pg + po + 4 * (idx - cec))?
                        } else {
                            return None;
                        };
                        add(self, first + (w & 0xff_ffff), enc);
                    }
                }
                _ => return None,
            }
        }
        self.end = m.base + r32(io + 12 * (ic - 1))? as u64;
        Some(())
    }

    /// The call-site table of one LSDA: the ranges of `func` that have a landing pad.
    fn read_lsda(&mut self, m: &Macho, func: u64, fend: u64, lsda: u64) -> Option<()> {
        let mut r = Rd::at(m, lsda)?;
        let lp_enc = r.u8()?;
        // landing pads are relative to the function start unless the table gives another base, which
        // compilers do not emit for arm64 (it would be pc-relative: refuse it instead of guessing)
        if lp_enc != 0xff {
            return None;
        }
        if r.u8()? != 0xff {
            r.uleb()?; // offset of the type table, which only the runtime reads
        }
        let cs_enc = r.u8()?;
        let len = r.uleb()? as usize;
        let end = r.p.checked_add(len)?;
        let mut sites = vec![];
        while r.p < end {
            let (start, n, pad) = (r.enc(cs_enc)?, r.enc(cs_enc)?, r.enc(cs_enc)?);
            r.uleb()?; // action
            if pad == 0 {
                continue;
            }
            let (s, e, lp) = (func + start, func + start + n, func + pad);
            // a pad outside its function is not something a goto can reach: distrust the whole table, and
            // leave the function's calls to pop the frame
            if lp >= fend || lp % 4 != 0 || e > fend {
                return None;
            }
            sites.push((s, e, lp));
        }
        for (s, e, lp) in sites {
            self.sites.insert(s, (e, lp));
            self.pads.insert(lp);
        }
        Some(())
    }

    /// The range holding `pc`: (start, encoding, LSDA).
    fn range(&self, pc: u64) -> Option<(u64, u32, u64)> {
        if pc >= self.end {
            return None;
        }
        self.ranges.range(..=pc).next_back().map(|(&s, &(enc, lsda))| (s, enc, lsda))
    }

    /// The check for the call instruction at `pc`.
    pub fn site(&self, pc: u64) -> Site {
        let pad = self.sites.range(..=pc).next_back().filter(|(_, &(end, _))| pc < end).map(|(_, &(_, lp))| lp);
        let key = match self.range(pc) {
            // no pad here, and a rule that is the same for the whole range
            Some((start, enc, _)) if pad.is_none() && enc & MODE_MASK != MODE_DWARF => start,
            _ => pc,
        };
        Site { pad, key }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::macho::{Sect, Seg};

    const BASE: u64 = 0x1_0000_0000;

    fn image(text: Vec<u8>, sects: &[(&str, u64, u64)]) -> Macho {
        let sects = sects
            .iter()
            .map(|&(name, off, size)| Sect {
                seg: "__TEXT".into(),
                name: name.into(),
                addr: BASE + off,
                size,
                offset: off as u32,
                align: 2,
                flags: 0,
                reserved1: 0,
                reserved2: 0,
                reserved3: 0,
            })
            .collect();
        let seg = Seg {
            name: "__TEXT".into(),
            vmaddr: BASE,
            vmsize: text.len() as u64,
            fileoff: 0,
            filesize: text.len() as u64,
            maxprot: 5,
            initprot: 5,
            flags: 0,
            sects,
        };
        Macho {
            data: text,
            ncmds: 0,
            flags: 0,
            filetype: 2,
            cpusubtype: 0,
            segs: vec![seg],
            cmds: vec![],
            entryoff: None,
            func_starts: vec![],
            data_in_code: vec![],
            imports: vec![],
            fixups: Default::default(),
            syms: vec![],
            indirect: vec![],
            undef_names: vec![],
            exports_trie: None,
            encrypted: false,
            base: BASE,
        }
    }

    fn put32(b: &mut [u8], at: usize, v: u32) {
        b[at..at + 4].copy_from_slice(&v.to_le_bytes());
    }

    /// Three ranges: 0x1000 frame-based with an LSDA, 0x1100 DWARF, 0x1200 frame-based; end 0x1300.
    /// One compressed page for the first two, one regular page for the third.
    fn sample() -> Macho {
        let mut t = vec![0u8; 0x4000];
        let u = 0x2000;
        put32(&mut t, u, 1);
        put32(&mut t, u + 4, 28); // common encodings
        put32(&mut t, u + 8, 1);
        put32(&mut t, u + 12, 32); // personalities
        put32(&mut t, u + 16, 0);
        put32(&mut t, u + 20, 32); // index
        put32(&mut t, u + 24, 3);
        put32(&mut t, u + 28, 0x0400_0000); // common[0]: frame-based
        // index: (function offset, page, lsda index)
        for (k, (f, pg, l)) in [(0x1000, 0x80, 0x70), (0x1200, 0xc0, 0x78), (0x1300, 0, 0x78)].into_iter().enumerate() {
            put32(&mut t, u + 32 + 12 * k, f);
            put32(&mut t, u + 36 + 12 * k, pg);
            put32(&mut t, u + 40 + 12 * k, l);
        }
        put32(&mut t, u + 0x70, 0x1000); // lsda index: function 0x1000 -> 0x3000
        put32(&mut t, u + 0x74, 0x3000);
        // compressed page: 2 entries, 1 page-local encoding (the DWARF one, index 1)
        put32(&mut t, u + 0x80, 3);
        t[u + 0x84..u + 0x8c].copy_from_slice(&[12, 0, 2, 0, 20, 0, 1, 0]);
        put32(&mut t, u + 0x8c, 0); // function +0, common[0]
        put32(&mut t, u + 0x90, 0x0100_0100); // function +0x100, local[0]
        put32(&mut t, u + 0x94, 0x0300_0040); // DWARF, FDE at 0x40
        // regular page: 1 entry
        put32(&mut t, u + 0xc0, 2);
        t[u + 0xc4..u + 0xc8].copy_from_slice(&[8, 0, 1, 0]);
        put32(&mut t, u + 0xc8, 0x1200);
        put32(&mut t, u + 0xcc, 0x0400_0001);
        // LSDA of 0x1000: no lpstart, no type table, uleb call sites:
        // [0x10, 0x18) -> pad 0x80, [0x20, 0x24) -> no pad, [0x30, 0x40) -> pad 0x90
        t[0x3000..0x3010].copy_from_slice(&[0xff, 0xff, 0x01, 14, 0x10, 0x08, 0x80, 0x01, 0, 0x20, 0x04, 0, 0, 0x30, 0x10, 0x90]);
        t[0x3010..0x3012].copy_from_slice(&[0x01, 1]);
        image(t, &[("__unwind_info", 0x2000, 0x100), ("__eh_frame", 0x2800, 0x80), ("__gcc_except_tab", 0x3000, 0x20)])
    }

    #[test]
    fn ranges_and_sites() {
        let e = EhInfo::parse(&sample());
        assert_eq!(e.unwind_info, (0x2000, 0x100));
        assert_eq!(e.eh_frame, (0x2800, 0x80));
        assert_eq!(e.end, BASE + 0x1300);
        let got: Vec<_> = e.ranges.iter().map(|(&s, &(enc, l))| (s - BASE, enc, l)).collect();
        assert_eq!(got, [(0x1000, 0x0400_0000, BASE + 0x3000), (0x1100, 0x0300_0040, 0), (0x1200, 0x0400_0001, 0)]);
        assert_eq!(e.pads.iter().map(|p| p - BASE).collect::<Vec<_>>(), [0x1080, 0x1090]);
        // a call inside a call-site range with a pad lands there, and names itself
        assert_eq!(e.site(BASE + 0x1014), Site { pad: Some(BASE + 0x1080), key: BASE + 0x1014 });
        assert_eq!(e.site(BASE + 0x103c), Site { pad: Some(BASE + 0x1090), key: BASE + 0x103c });
        // outside every range with a pad: the frame is popped, by the range's one rule
        assert_eq!(e.site(BASE + 0x1018), Site { pad: None, key: BASE + 0x1000 });
        assert_eq!(e.site(BASE + 0x1020), Site { pad: None, key: BASE + 0x1000 });
        assert_eq!(e.site(BASE + 0x1204), Site { pad: None, key: BASE + 0x1200 });
        // a DWARF rule depends on the pc
        assert_eq!(e.site(BASE + 0x1150), Site { pad: None, key: BASE + 0x1150 });
        // past the last range, or before the first: nothing known, the runtime is asked about the call itself
        assert_eq!(e.site(BASE + 0x1300), Site { pad: None, key: BASE + 0x1300 });
        assert_eq!(e.site(BASE + 0x800), Site { pad: None, key: BASE + 0x800 });
    }

    #[test]
    fn broken_tables_are_ignored() {
        let mut m = sample();
        m.data[0x2000] = 9; // version
        let e = EhInfo::parse(&m);
        assert!(e.ranges.is_empty() && e.pads.is_empty());
        assert_eq!(e.unwind_info, (0, 0));
        // a pad outside its function drops that function's sites, not the ranges
        let mut m = sample();
        m.data[0x300f] = 0x91; // the last pad becomes 0x1000 + 0x91: misaligned
        let e = EhInfo::parse(&m);
        assert_eq!(e.ranges.len(), 3);
        assert!(e.sites.is_empty());
    }

    #[test]
    fn no_tables() {
        let e = EhInfo::parse(&image(vec![0; 0x100], &[]));
        assert!(e.ranges.is_empty());
        assert_eq!(e.site(BASE + 0x10), Site { pad: None, key: BASE + 0x10 });
    }
}
