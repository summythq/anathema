//! The per-program glue the C backend writes as ftab.c, entries.s, bridges.s and vbridges.c, as a Mach-O object made
//! here (no assembler, no C compiler): entry stubs, typed entries, the table of entries without room, the function table
//! and its constants, the register-argument stand-ins, the generic bridges, and the data the other bridges use. Those
//! other bridges are Cranelift functions (clif::define_bridges), which reach imports and this data through the symbols
//! named by the functions below. Every symbol and byte follows what main.rs and bridge.rs write as text, so the runtime
//! and the linker see the same thing.

use object::write::{Object, Relocation, SectionId, Symbol, SymbolId, SymbolSection};
use object::{Architecture, BinaryFormat, Endianness, RelocationFlags, SectionKind, SymbolFlags, SymbolKind, SymbolScope};
use std::collections::HashMap;

/// Names of the data the Cranelift bridges use (without the Mach-O underscore; cranelift-object adds it).
pub fn target_slot(i: usize) -> String {
    format!("aotg_t_{i}")
}
pub fn stret_slot(i: usize) -> String {
    format!("aotg_s_{i}")
}
pub fn fatal_name(i: usize) -> String {
    format!("aotg_n_{i}")
}
pub fn csig_cache(i: usize) -> String {
    format!("aotg_cs_{i}")
}
pub fn swift_pk(i: usize) -> String {
    format!("aotg_pk_{i}")
}
pub fn valist_fn(i: usize) -> String {
    format!("aotg_vf_{i}")
}
pub fn regarg_name(k: usize) -> String {
    format!("aotg_ra_{k}")
}
pub fn regarg_fn(k: usize) -> String {
    format!("aotg_rf_{k}")
}

pub struct Entry {
    /// arm address of the function start
    pub start: u64,
    /// the unit's first entry (its U_ symbol)
    pub first: u64,
    /// entry index, with bit 32 = returns plainly (main.rs)
    pub word: u64,
    /// the word of a second entry, for the Swift metadata that names the function as a witness (D_ stub, swiftdoors.rs)
    pub door: Option<u64>,
    /// ObjC type encoding when it is entered by signature (T_ stub)
    pub typed: Option<String>,
}

pub struct In<'a> {
    /// which parts this object makes (1 entries, 2 tables, 4 bridges); the others come from the C glue
    pub parts: u8,
    pub base: u64,
    pub entries: Vec<Entry>,
    /// entries without room for a jump (their stub stands in for them)
    pub noroom: Vec<u64>,
    pub code_lo: u64,
    pub code_hi: u64,
    pub name: &'a str,
    pub eh_sect: [u64; 4],
    /// the thread-local variable descriptors: {offset from the image base, end}
    pub tlv_sect: [u64; 2],
    /// Swift functions that convert values for native callers (swiftdoors.rs)
    pub swdoors: Vec<u64>,
    pub variadic_sel: Vec<(&'static str, u8, u8, u8)>,
    /// imports the bridges reach: (index, x86 symbol name with its underscore)
    pub targets: Vec<(usize, String)>,
    /// generic bridges: an asm stub each
    pub generic: Vec<(usize, String)>,
    /// setjmp bridges: (index, which: bridge::Kind::SetJmp)
    pub setjmp: Vec<(usize, u8)>,
    /// stret partners of msgSend bridges: (index, symbol)
    pub stret: Vec<(usize, String)>,
    /// fatal bridges: (index, name as given to aot_fatal_call)
    pub fatal: Vec<(usize, String)>,
    /// csig bridges: (index, encoding)
    pub csig: Vec<(usize, String)>,
    /// Swift packed-argument bridges
    pub swiftpk: Vec<(usize, &'static [(u16, u16, u16)])>,
    /// va_list callees by direct name: (index, symbol with underscore)
    pub valist: Vec<(usize, String)>,
    /// register-argument entry points: (arm import name, plain x86 function with underscore)
    pub regarg: Vec<(String, String)>,
    pub icsig: Vec<(String, String)>,
}

struct W {
    o: Object<'static>,
    syms: HashMap<String, SymbolId>,
}

const R_UNSIGNED: u8 = 0;
const R_SIGNED: u8 = 1;
const R_BRANCH: u8 = 2;
const R_GOT_LOAD: u8 = 3;

impl W {
    fn sym(&mut self, name: &str) -> SymbolId {
        if let Some(&s) = self.syms.get(name) {
            return s;
        }
        let s = self.o.add_symbol(Symbol {
            name: name.as_bytes().to_vec(),
            value: 0,
            size: 0,
            kind: SymbolKind::Unknown,
            scope: SymbolScope::Dynamic,
            weak: false,
            section: SymbolSection::Undefined,
            flags: SymbolFlags::None,
        });
        self.syms.insert(name.to_string(), s);
        s
    }
    /// define `name` at `off` of `sec` (global and private extern, as `visibility("hidden")` and `.globl` in an
    /// image: the merge resolves by name either way)
    fn def(&mut self, name: &str, sec: SectionId, off: u64, kind: SymbolKind, scope: SymbolScope) {
        let s = Symbol {
            name: name.as_bytes().to_vec(),
            value: off,
            size: 0,
            kind,
            scope,
            weak: false,
            section: SymbolSection::Section(sec),
            flags: SymbolFlags::None,
        };
        match self.syms.get(name) {
            Some(&id) => {
                let old = self.o.symbol_mut(id);
                *old = s;
            }
            None => {
                let id = self.o.add_symbol(s);
                self.syms.insert(name.to_string(), id);
            }
        }
    }
    fn reloc(&mut self, sec: SectionId, off: u64, target: &str, r_type: u8, pcrel: bool, len: u8) {
        let symbol = self.sym(target);
        // the object crate takes ELF-style addends (S + A - P) and stores A + 4 as Mach-O's implicit one for a 32-bit
        // pc-relative field: -4 leaves the field 0, which is what the assembler writes for these
        let addend = if pcrel { -4 } else { 0 };
        self.o
            .add_relocation(sec, Relocation { offset: off, symbol, addend, flags: RelocationFlags::MachO { r_type: object::macho::RelocationType(r_type), r_pcrel: pcrel, r_length: len } })
            .unwrap();
    }
}

fn align(v: &mut Vec<u8>, a: usize, fill: u8) {
    while v.len() % a != 0 {
        v.push(fill);
    }
}

/// The glue object.
pub fn emit(g: &In) -> Result<Vec<u8>, String> {
    let mut o = Object::new(BinaryFormat::MachO, Architecture::X86_64, Endianness::Little);
    o.set_mangling(object::write::Mangling::None);
    o.set_subsections_via_symbols();
    let mut w = W { o, syms: HashMap::new() };
    let text = w.o.add_section(b"__TEXT".to_vec(), b"__text".to_vec(), SectionKind::Text);
    let cnst = w.o.add_section(b"__TEXT".to_vec(), b"__const".to_vec(), SectionKind::ReadOnlyData);
    let cstr = w.o.add_section(b"__TEXT".to_vec(), b"__cstring".to_vec(), SectionKind::ReadOnlyString);
    let dcon = w.o.add_section(b"__DATA".to_vec(), b"__const".to_vec(), SectionKind::ReadOnlyDataWithRel);
    let data = w.o.add_section(b"__DATA".to_vec(), b"__data".to_vec(), SectionKind::Data);

    // strings: one copy each, local symbols
    let mut strs: HashMap<String, String> = HashMap::new();
    let mut cs: Vec<u8> = vec![];
    let mut cstr_syms: Vec<(String, u64)> = vec![];
    let mut string = |s: &str, cs: &mut Vec<u8>, cstr_syms: &mut Vec<(String, u64)>| -> String {
        if let Some(n) = strs.get(s) {
            return n.clone();
        }
        let n = format!("_aotg_str{}", strs.len());
        cstr_syms.push((n.clone(), cs.len() as u64));
        cs.extend_from_slice(s.as_bytes());
        cs.push(0);
        strs.insert(s.to_string(), n.clone());
        n
    };

    // ---- __text: entry stubs between aot_stubs_lo and aot_stubs_hi, then the asm bridges
    let mut t: Vec<u8> = vec![];
    let mut trel: Vec<(u64, String, u8)> = vec![];
    let (pe, pt, pb) = (g.parts & 1 != 0, g.parts & 2 != 0, g.parts & 4 != 0);
    let mut tsyms: Vec<(String, u64)> = if pe { vec![("_aot_stubs_lo".into(), 0)] } else { vec![] };
    let mut stub_off: HashMap<u64, u64> = HashMap::new();
    for (e, word, second) in g.entries.iter().filter(|_| pe).flat_map(|e| [(e, Some(e.word), false), (e, e.door, true)]) {
        let Some(word) = word else { continue };
        align(&mut t, 8, 0x90);
        if !second {
            stub_off.insert(e.start, t.len() as u64);
        }
        tsyms.push((format!("_{}_{:x}", if second { 'D' } else { 'E' }, e.start), t.len() as u64));
        // lea r11, [rip + _U_first]
        t.extend_from_slice(&[0x4c, 0x8d, 0x1d]);
        trel.push((t.len() as u64, format!("_U_{:x}", e.first), R_SIGNED));
        t.extend_from_slice(&[0; 4]);
        // mov r10, word (sign-extended imm32 when it fits, as the assembler picks)
        if word <= 0x7fff_ffff {
            t.extend_from_slice(&[0x49, 0xc7, 0xc2]);
            t.extend_from_slice(&(word as u32).to_le_bytes());
        } else {
            t.extend_from_slice(&[0x49, 0xba]);
            t.extend_from_slice(&word.to_le_bytes());
        }
        // jmp _aot_enter
        t.push(0xe9);
        trel.push((t.len() as u64, "_aot_enter".into(), R_BRANCH));
        t.extend_from_slice(&[0; 4]);
    }
    // typed entries: TE_ records in __data (U_, entry, encoding, 0), a stub that hands them to aot_enter_typed
    let mut d: Vec<u8> = vec![];
    let mut drel: Vec<(u64, String)> = vec![];
    let mut dsyms: Vec<(String, u64)> = vec![];
    for e in g.entries.iter().filter(|e| pe && e.typed.is_some()) {
        align(&mut d, 8, 0);
        let te = format!("_TE_{:x}", e.start);
        dsyms.push((te.clone(), d.len() as u64));
        drel.push((d.len() as u64, format!("_U_{:x}", e.first)));
        d.extend_from_slice(&[0; 8]);
        d.extend_from_slice(&(e.word & 0xffff_ffff).to_le_bytes());
        let enc = string(e.typed.as_ref().unwrap(), &mut cs, &mut cstr_syms);
        drel.push((d.len() as u64, enc));
        d.extend_from_slice(&[0; 8]);
        d.extend_from_slice(&[0; 8]);
        align(&mut t, 8, 0x90);
        stub_off.insert(e.start | 1 << 63, t.len() as u64);
        tsyms.push((format!("_T_{:x}", e.start), t.len() as u64));
        t.extend_from_slice(&[0x4c, 0x8d, 0x1d]);
        trel.push((t.len() as u64, te, R_SIGNED));
        t.extend_from_slice(&[0; 4]);
        t.push(0xe9);
        trel.push((t.len() as u64, "_aot_enter_typed".into(), R_BRANCH));
        t.extend_from_slice(&[0; 4]);
    }
    if pe {
        tsyms.push(("_aot_stubs_hi".into(), t.len() as u64));
    }
    // register-argument stand-ins: never run, only their addresses count
    let regarg_names: std::collections::HashSet<&str> = g.regarg.iter().map(|r| r.0.as_str()).collect();
    for (name, _) in &g.regarg {
        align(&mut t, 16, 0x90);
        tsyms.push((name.clone(), t.len() as u64));
        t.extend_from_slice(&[0x0f, 0x0b]);
    }
    // generic bridges: mov rsi, [rip + target@GOTPCREL]; jmp _aot_call_generic
    for (i, name) in &g.generic {
        align(&mut t, 16, 0x90);
        tsyms.push((format!("_B_{i}"), t.len() as u64));
        t.extend_from_slice(&[0x48, 0x8b, 0x35]);
        trel.push((t.len() as u64, name.clone(), R_GOT_LOAD));
        t.extend_from_slice(&[0; 4]);
        t.push(0xe9);
        trel.push((t.len() as u64, "_aot_call_generic".into(), R_BRANCH));
        t.extend_from_slice(&[0; 4]);
    }

    // setjmp bridges: mov esi, which; jmp _aot_setjmp (it saves the state of the lifted code that called the bridge)
    for &(i, how) in &g.setjmp {
        align(&mut t, 16, 0x90);
        tsyms.push((format!("_B_{i}"), t.len() as u64));
        t.push(0xbe);
        t.extend_from_slice(&(how as u32).to_le_bytes());
        t.push(0xe9);
        trel.push((t.len() as u64, "_aot_setjmp".into(), R_BRANCH));
        t.extend_from_slice(&[0; 4]);
    }

    // ---- __TEXT,__const: the entries without room (image offset, stub - aot_stubs_lo), aot_name
    let mut c: Vec<u8> = vec![];
    let mut csyms: Vec<(String, u64)> = vec![];
    if pe {
    csyms.push(("_aot_noroom".into(), 0));
    for s in &g.noroom {
        let typed = g.entries.iter().any(|e| e.start == *s && e.typed.is_some());
        let off = stub_off.get(&if typed { s | 1 << 63 } else { *s }).ok_or_else(|| format!("no stub for the entry {s:#x} without room"))?;
        c.extend_from_slice(&((s - g.base) as u32).to_le_bytes());
        c.extend_from_slice(&(*off as u32).to_le_bytes());
    }
    c.extend_from_slice(&[0; 8]);
    csyms.push(("_aot_nnoroom".into(), c.len() as u64));
    c.extend_from_slice(&(g.noroom.len() as u32).to_le_bytes());
    }
    align(&mut c, 8, 0);
    let mut put_u64 = |c: &mut Vec<u8>, csyms: &mut Vec<(String, u64)>, n: &str, v: &[u64]| {
        align(c, 8, 0);
        csyms.push((n.to_string(), c.len() as u64));
        for x in v {
            c.extend_from_slice(&x.to_le_bytes());
        }
    };
    if pt {
    put_u64(&mut c, &mut csyms, "_aot_nftab", &[g.entries.len() as u64]);
    put_u64(&mut c, &mut csyms, "_aot_code_lo", &[g.code_lo]);
    put_u64(&mut c, &mut csyms, "_aot_code_hi", &[g.code_hi]);
    put_u64(&mut c, &mut csyms, "_aot_eh_sect", &g.eh_sect);
    put_u64(&mut c, &mut csyms, "_aot_tlv_sect", &g.tlv_sect);
    put_u64(&mut c, &mut csyms, "_aot_swdoors", &g.swdoors);
    c.extend_from_slice(&[0; 8]);
    put_u64(&mut c, &mut csyms, "_aot_nvariadic_sel", &[g.variadic_sel.len() as u64]);
    csyms.push(("_aot_name".into(), c.len() as u64));
    c.extend_from_slice(g.name.as_bytes());
    c.push(0);
    }
    align(&mut c, 4, 0);
    if pb {
    csyms.push(("_aot_nicsig".into(), c.len() as u64));
    c.extend_from_slice(&(g.icsig.len() as u32).to_le_bytes());
    // Swift packed-argument tables (u16 triples)
    for (i, pk) in &g.swiftpk {
        align(&mut c, 2, 0);
        csyms.push((format!("_{}", swift_pk(*i)), c.len() as u64));
        for &(a, b, z) in pk.iter() {
            for v in [a, b, z] {
                c.extend_from_slice(&v.to_le_bytes());
            }
        }
    }
    }

    // ---- __DATA,__const: the function table, the variadic selectors, icsig names, the import slots
    let mut dc: Vec<u8> = vec![];
    let mut dcrel: Vec<(u64, String)> = vec![];
    let mut dcsyms: Vec<(String, u64)> = if pt { vec![("_aot_ftab".into(), 0)] } else { vec![] };
    for e in g.entries.iter().filter(|_| pt) {
        dc.extend_from_slice(&(e.start - g.base).to_le_bytes());
        dcrel.push((dc.len() as u64, format!("_U_{:x}", e.first)));
        dc.extend_from_slice(&[0; 8]);
        dc.extend_from_slice(&(e.word & 0xffff_ffff).to_le_bytes());
    }
    align(&mut dc, 8, 0);
    if pt {
        dcsyms.push(("_aot_variadic_sel".into(), dc.len() as u64));
    }
    for (sel, n, f, k) in g.variadic_sel.iter().filter(|_| pt) {
        let s = string(sel, &mut cs, &mut cstr_syms);
        dcrel.push((dc.len() as u64, s));
        dc.extend_from_slice(&[0; 8]);
        dc.extend_from_slice(&[*n, *f, *k, 0, 0, 0, 0, 0]);
    }
    if pb {
        dcsyms.push(("_aot_icsig_names".into(), dc.len() as u64));
    }
    for (n, _) in g.icsig.iter().filter(|_| pb) {
        let s = string(n, &mut cs, &mut cstr_syms);
        dcrel.push((dc.len() as u64, s));
        dc.extend_from_slice(&[0; 8]);
    }
    // a pointer slot per import, stret target and register-argument pair: the bridges load these (a GOT of our own)
    let mut slot = |dc: &mut Vec<u8>, dcrel: &mut Vec<(u64, String)>, dcsyms: &mut Vec<(String, u64)>, name: String, target: &str| {
        dcsyms.push((format!("_{name}"), dc.len() as u64));
        dcrel.push((dc.len() as u64, target.to_string()));
        dc.extend_from_slice(&[0; 8]);
    };
    for (i, sym) in &g.targets {
        slot(&mut dc, &mut dcrel, &mut dcsyms, target_slot(*i), sym);
    }
    for (i, sym) in &g.stret {
        slot(&mut dc, &mut dcrel, &mut dcsyms, stret_slot(*i), sym);
    }
    for (i, sym) in &g.valist {
        slot(&mut dc, &mut dcrel, &mut dcsyms, valist_fn(*i), sym);
    }
    for (k, (name, func)) in g.regarg.iter().enumerate() {
        slot(&mut dc, &mut dcrel, &mut dcsyms, regarg_name(k), name);
        slot(&mut dc, &mut dcrel, &mut dcsyms, regarg_fn(k), func);
    }
    // fatal call names: pointers would do, but the bridges want the string itself: a symbol on it
    let mut fatal_syms: Vec<(String, String)> = vec![];
    for (i, n) in &g.fatal {
        let s = string(n, &mut cs, &mut cstr_syms);
        fatal_syms.push((format!("_{}", fatal_name(*i)), s));
    }

    // ---- __DATA,__data: csig caches ({encoding, 0}, written by the runtime)
    for (i, enc) in &g.csig {
        align(&mut d, 8, 0);
        dsyms.push((format!("_{}", csig_cache(*i)), d.len() as u64));
        let s = string(enc, &mut cs, &mut cstr_syms);
        drel.push((d.len() as u64, s));
        d.extend_from_slice(&[0; 16]);
    }
    align(&mut d, 8, 0);
    if pb {
        dsyms.push(("_aot_icsig_cc".into(), d.len() as u64));
    }
    for (_, e) in g.icsig.iter().filter(|_| pb) {
        let s = string(e, &mut cs, &mut cstr_syms);
        drel.push((d.len() as u64, s));
        d.extend_from_slice(&[0; 16]);
    }
    if d.is_empty() {
        d.extend_from_slice(&[0; 8]);
    }

    // ---- lay out and symbolize
    let toff = w.o.append_section_data(text, &t, 16);
    let coff = w.o.append_section_data(cnst, &c, 8);
    let sofs = w.o.append_section_data(cstr, &cs, 1);
    let dcoff = w.o.append_section_data(dcon, &dc, 8);
    let doff = w.o.append_section_data(data, &d, 8);
    for (n, off) in &cstr_syms {
        w.def(n, cstr, sofs + off, SymbolKind::Data, SymbolScope::Compilation);
    }
    let hidden = SymbolScope::Linkage;
    for (n, off) in &tsyms {
        let global = n.starts_with("_E_") || n.starts_with("_D_") || n.starts_with("_T_") || n.starts_with("_B_") || n.starts_with("_aot_stubs") || regarg_names.contains(n.as_str());
        w.def(n, text, toff + off, SymbolKind::Text, if global { SymbolScope::Dynamic } else { hidden });
    }
    for (n, off) in &csyms {
        w.def(n, cnst, coff + off, SymbolKind::Data, hidden);
    }
    for (n, off) in &dcsyms {
        w.def(n, dcon, dcoff + off, SymbolKind::Data, hidden);
    }
    for (n, off) in &dsyms {
        w.def(n, data, doff + off, SymbolKind::Data, hidden);
    }
    for (n, s) in &fatal_syms {
        let off = cstr_syms.iter().find(|(m, _)| m == s).unwrap().1;
        w.def(n, cstr, sofs + off, SymbolKind::Data, hidden);
    }
    for (off, target, ty) in trel {
        let len = 2;
        w.reloc(text, toff + off, &target, ty, true, len);
    }
    for (off, target) in dcrel {
        w.reloc(dcon, dcoff + off, &target, R_UNSIGNED, false, 3);
    }
    for (off, target) in drel {
        w.reloc(data, doff + off, &target, R_UNSIGNED, false, 3);
    }
    w.o.write().map_err(|e| e.to_string())
}
