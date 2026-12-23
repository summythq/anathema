//! Objective-C metadata of the input image: the method lists of its classes, metaclasses and
//! categories give each method IMP's type encoding. x86 code (objc_msgSend in libobjc, AppKit
//! calling an override) enters those IMPs with the SysV convention; where the encoding has
//! structs or many arguments the plain register mapping is wrong, so those entries are
//! marshalled by signature instead.

use crate::macho::{cstr, Macho};
use std::collections::BTreeMap;

fn sects<'a>(m: &'a Macho, name: &'a str) -> impl Iterator<Item = &'a crate::macho::Sect> + 'a {
    m.segs.iter().flat_map(|s| s.sects.iter()).filter(move |s| s.name == name)
}

fn types_at(m: &Macho, a: u64) -> Option<String> {
    let o = m.off_of(a)?;
    let s = cstr(&m.data, o);
    if s.is_empty() { None } else { Some(s) }
}

fn method_list(m: &Macho, ml: u64, out: &mut BTreeMap<u64, String>) {
    if ml == 0 {
        return;
    }
    let (Some(flags), Some(count)) = (m.r32(ml), m.r32(ml + 4)) else { return };
    let entsize = (flags & 0xfffc) as u64;
    let relative = flags & 0x8000_0000 != 0;
    if count > 100_000 || entsize == 0 {
        return;
    }
    for i in 0..count as u64 {
        let e = ml + 8 + i * entsize;
        let (types, imp) = if relative {
            let rel = |f: u64| m.r32(f).map(|v| (f as i64 + v as i32 as i64) as u64);
            (rel(e + 4), rel(e + 8))
        } else {
            (m.ptr_at(e + 8), m.ptr_at(e + 16))
        };
        if let (Some(t), Some(imp)) = (types, imp) {
            if imp == 0 {
                continue;
            }
            if let Some(enc) = types_at(m, t) {
                out.insert(imp, enc);
            }
        }
    }
}

fn class(m: &Macho, cls: u64, out: &mut BTreeMap<u64, String>) {
    let Some(data) = m.ptr_at(cls + 32) else { return };
    let ro = data & !7;
    if let Some(ml) = m.ptr_at(ro + 32) {
        method_list(m, ml, out);
    }
}

/// IMP address -> method type encoding, for every method defined in the image.
pub fn method_types(m: &Macho) -> BTreeMap<u64, String> {
    let mut out = named_method_types(m);
    // Then the lists that no class or category of the image names. A Swift class whose superclass is another
    // module's Swift class (App_Store.ShelfPagingControlsView: AppStoreKit.LegacyClickableView) is not in
    // __objc_classlist: the runtime realizes it through its metadata, and its class_ro_t and method list sit in
    // __objc_data. A generic class's class_ro_t is only in its metadata pattern. Their methods (AppKit overrides
    // like -frame, which x86 callers reach with objc_msgSend_stret) were entered with the plain register mapping:
    // ShelfPagingControlsView's -frame got the result address as self and sent super's -[NSView frame] to it
    // (App Store, SIGSEGV under -[NSView(NSSafeAreas) computedSafeAreaInsets] after Continue).
    for (imp, enc, _) in unnamed_method_lists(m) {
        out.entry(imp).or_insert(enc);
    }
    out
}

/// IMP address -> method type encoding, for the methods of the classes and categories the image lists.
pub fn named_method_types(m: &Macho) -> BTreeMap<u64, String> {
    let mut out = BTreeMap::new();
    for s in sects(m, "__objc_classlist").chain(sects(m, "__objc_nlclslist")) {
        for k in 0..s.size / 8 {
            let Some(c) = m.ptr_at(s.addr + 8 * k) else { continue };
            class(m, c, &mut out);
            if let Some(meta) = m.ptr_at(c) {
                class(m, meta, &mut out);
            }
        }
    }
    for s in sects(m, "__objc_catlist").chain(sects(m, "__objc_nlcatlist")) {
        for k in 0..s.size / 8 {
            let Some(cat) = m.ptr_at(s.addr + 8 * k) else { continue };
            for off in [16, 24] {
                if let Some(ml) = m.ptr_at(cat + off) {
                    method_list(m, ml, &mut out);
                }
            }
        }
    }
    out
}

/// Every method list found by its shape in the sections that hold them, as (IMP, type encoding, selector). A list counts only
/// when its header is one ld64 or the Swift compiler writes and every entry names a selector, a type encoding and code
/// of this image; protocol lists (no IMPs) and the other structures of those sections never pass.
pub fn unnamed_method_lists(m: &Macho) -> Vec<(u64, String, String)> {
    let ranges = |names: &[&str]| -> Vec<(u64, u64)> {
        m.segs.iter().flat_map(|s| s.sects.iter()).filter(|s| names.contains(&s.name.as_str())).map(|s| (s.addr, s.addr + s.size)).collect()
    };
    let methname = ranges(&["__objc_methname"]);
    let methtype = ranges(&["__objc_methtype", "__objc_methname", "__cstring"]);
    let selrefs = ranges(&["__objc_selrefs"]);
    let code: Vec<(u64, u64)> = m
        .segs
        .iter()
        .flat_map(|s| s.sects.iter())
        .filter(|s| s.flags & 0x8000_0400 != 0)
        .map(|s| (s.addr, s.addr + s.size))
        .collect();
    let within = |r: &[(u64, u64)], a: u64| r.iter().any(|&(lo, hi)| a >= lo && a < hi);
    let rel = |f: u64| m.r32(f).map(|v| (f as i64 + v as i32 as i64) as u64);
    let encoding = |a: u64| -> Option<String> {
        if !within(&methtype, a) {
            return None;
        }
        let e = types_at(m, a)?;
        let ok = e.len() < 4096
            && e.bytes().next().is_some_and(|c| b"vc@:#*^{([BCsSiIlLqQfdDbr?NnoORVA<".contains(&c))
            && e.bytes().all(|c| c.is_ascii_alphanumeric() || b"@:#*^{}()[]<>?=_\",.$-+ ".contains(&c));
        ok.then_some(e)
    };
    let mut out = vec![];
    for (lo, hi) in ranges(&["__objc_const", "__objc_methlist", "__objc_data"]) {
        let mut a = lo;
        'next: while a + 8 <= hi {
            let (Some(flags), Some(count)) = (m.r32(a), m.r32(a + 4)) else { break };
            let relative = match flags {
                0x8000_000c => true,
                24 => false,
                _ => {
                    a += 4;
                    continue;
                }
            };
            let entsize = (flags & 0xfffc) as u64;
            if count == 0 || count > 4096 || a + 8 + count as u64 * entsize > hi {
                a += 4;
                continue;
            }
            let mut found = vec![];
            for i in 0..count as u64 {
                let e = a + 8 + i * entsize;
                let (name, types, imp) = if relative {
                    let sr = rel(e).filter(|&r| within(&selrefs, r));
                    (sr.and_then(|r| m.ptr_at(r)), rel(e + 4), rel(e + 8))
                } else {
                    (m.ptr_at(e), m.ptr_at(e + 8), m.ptr_at(e + 16))
                };
                let enc = types.and_then(encoding);
                match (name.filter(|&n| within(&methname, n)), enc, imp.filter(|&f| within(&code, f))) {
                    (Some(n), Some(enc), Some(imp)) => found.push((imp, enc, types_at(m, n).unwrap_or_default())),
                    _ => {
                        a += 4;
                        continue 'next;
                    }
                }
            }
            out.extend(found);
            a += 8 + count as u64 * entsize;
        }
    }
    out
}

/// Where a type of an `@encode` string goes when passed by value.
#[derive(Debug, PartialEq)]
enum Pass {
    Void,
    /// so many words in integer registers, on both sides
    Int(usize),
    /// so many floating point registers with the same contents on both sides
    Fp(usize),
    /// memory on one side, or other registers, or packed otherwise
    Differs,
}

/// Size, alignment and scalar members (offset, size, floating point) of an encoded type.
#[derive(Default)]
struct Layout {
    size: usize,
    align: usize,
    leaves: Vec<(usize, usize, bool)>,
}

/// Reads types of an `@encode` string. None: not understood (a union, a bit field, __int128, a vector, a C++ class, a struct
/// whose members are not given), and the caller stays with the signature-driven entry.
struct Types<'a> {
    b: &'a [u8],
    i: usize,
}

impl Types<'_> {
    fn peek(&self) -> u8 {
        self.b.get(self.i).copied().unwrap_or(0)
    }

    fn quoted(&mut self) -> Option<()> {
        if self.peek() == b'"' {
            self.i += 2 + self.b.get(self.i + 1..)?.iter().position(|&c| c == b'"')?;
        }
        Some(())
    }

    fn quals(&mut self) {
        while matches!(self.peek(), b'r' | b'n' | b'N' | b'o' | b'O' | b'R' | b'V' | b'A') {
            self.i += 1;
        }
    }

    fn number(&mut self) -> usize {
        let mut n = 0usize;
        while self.peek().is_ascii_digit() {
            n = n.saturating_mul(10).saturating_add((self.peek() - b'0') as usize);
            self.i += 1;
        }
        n
    }

    /// Past a bracketed part, `{..}`, `(..)`, `[..]` or `<..>`, whatever it holds.
    fn brackets(&mut self) -> Option<()> {
        let mut d = 0;
        loop {
            match self.peek() {
                0 => return None,
                b'"' => {
                    self.quoted()?;
                    continue;
                }
                b'{' | b'(' | b'[' | b'<' => d += 1,
                b'}' | b')' | b']' | b'>' => d -= 1,
                _ => {}
            }
            self.i += 1;
            if d == 0 {
                return Some(());
            }
        }
    }

    /// Past what a pointer points to: its layout does not matter, and it may be one we do not know.
    fn pointee(&mut self) -> Option<()> {
        self.quals();
        match self.peek() {
            b'{' | b'(' | b'[' => self.brackets(),
            b'^' => {
                self.i += 1;
                self.pointee()
            }
            b'@' => self.layout().map(|_| ()),
            b'b' => {
                self.i += 1;
                self.number();
                Some(())
            }
            0 => None,
            c if c.is_ascii_digit() => Some(()), // clang writes nothing for a vector
            _ => {
                self.i += 1;
                Some(())
            }
        }
    }

    fn layout(&mut self) -> Option<Layout> {
        self.quals();
        let c = self.peek();
        self.i += 1;
        let scalar = |size, fp| Some(Layout { size, align: size, leaves: vec![(0, size, fp)] });
        match c {
            b'c' | b'C' | b'B' => scalar(1, false),
            b's' | b'S' => scalar(2, false),
            b'i' | b'I' | b'l' | b'L' => scalar(4, false),
            b'q' | b'Q' | b'*' | b'#' | b':' | b'?' => scalar(8, false),
            b'f' => scalar(4, true),
            b'd' => scalar(8, true),
            b'v' => Some(Layout::default()),
            b'@' => {
                self.quoted()?;
                if self.peek() == b'?' {
                    self.i += 1;
                    if self.peek() == b'<' {
                        self.brackets()?;
                    }
                }
                scalar(8, false)
            }
            b'^' => {
                self.pointee()?;
                scalar(8, false)
            }
            b'[' => {
                let n = self.number();
                let e = self.layout()?;
                if self.peek() != b']' || n == 0 || e.size == 0 {
                    return None;
                }
                self.i += 1;
                // nothing past 16 bytes is looked at, apart from the size
                let leaves = (0..n.min(17)).flat_map(|k| e.leaves.iter().map(move |l| (k * e.size + l.0, l.1, l.2))).collect();
                Some(Layout { size: n.saturating_mul(e.size), align: e.align, leaves })
            }
            b'{' => {
                // a C++ class: it may have a copy constructor, which passes it by address, and the encoding does not say so
                while self.peek() != b'=' {
                    if matches!(self.peek(), 0 | b'}' | b'<') {
                        return None;
                    }
                    self.i += 1;
                }
                self.i += 1;
                let mut l = Layout { align: 1, ..Layout::default() };
                while self.peek() != b'}' {
                    self.quoted()?;
                    let m = self.layout()?;
                    if m.size == 0 {
                        return None;
                    }
                    let at = l.size.next_multiple_of(m.align);
                    l.leaves.extend(m.leaves.iter().map(|x| (at + x.0, x.1, x.2)));
                    l.size = at.saturating_add(m.size);
                    l.align = l.align.max(m.align);
                    if l.size > 1 << 20 {
                        return None;
                    }
                }
                self.i += 1;
                l.size = l.size.next_multiple_of(l.align);
                (l.size > 0).then_some(l)
            }
            _ => None,
        }
    }
}

fn pass(l: &Layout) -> Pass {
    if l.size == 0 {
        return Pass::Void;
    }
    if l.size > 16 {
        return Pass::Differs;
    }
    let (n, fp) = (l.leaves.len(), l.leaves.iter().filter(|x| x.2).count());
    if fp == n && l.leaves.iter().all(|x| x.1 == l.leaves[0].1) {
        // arm64: one register a member. x86_64: one for each 8 bytes, so two floats share one
        return if l.leaves[0].1 == 8 || n == 1 { Pass::Fp(n) } else { Pass::Differs };
    }
    // arm64 has the rest in integer registers; x86_64 only 8 bytes with an integer in them
    let words = l.size.div_ceil(8);
    if (0..words).all(|w| l.leaves.iter().any(|x| x.0 / 8 == w && !x.2)) { Pass::Int(words) } else { Pass::Differs }
}

/// Does each argument and the result of this encoding sit in the register that `aot_enter` pairs with the arm64 one (rdi, rsi,
/// rdx, rcx, r8, r9 with x0-x5, xmm0-7 with v0-v7, rax:rdx with x0:x1, xmm0-1 with v0-v1)? Then the function needs no
/// conversion. An NSRange and a CGPoint do, an NSRect does not (x86_64 passes it in memory). None: a type was not understood.
fn same_registers(enc: &str) -> Option<bool> {
    let mut t = Types { b: enc.as_bytes(), i: 0 };
    let (mut ints, mut fps, mut first, mut same) = (0, 0, true, true);
    while t.i < t.b.len() {
        if t.peek() == b'D' {
            return Some(false); // 80 bits on x86_64, a double on arm64
        }
        t.quals();
        // an array as an argument is its address (`float m[4]` is written `[4f]`), only inside a struct is it a value
        let p = if t.peek() == b'[' {
            t.brackets()?;
            Pass::Int(1)
        } else {
            pass(&t.layout()?)
        };
        if matches!(t.peek(), b'+' | b'-') {
            t.i += 1;
        }
        t.number();
        match p {
            Pass::Differs => same = false,
            _ if first => {}
            Pass::Int(n) => ints += n,
            Pass::Fp(n) => fps += n,
            Pass::Void => return None,
        }
        first = false;
    }
    // what does not fit goes on the stack: at another place, and x86_64 still gives the free registers to later arguments
    (!first).then_some(same && ints <= 6 && fps <= 8)
}

/// Does entering a function of this encoding from SysV need signature-driven marshalling? Only where the two conventions
/// disagree: the generic walk over the signature costs about as much as the whole plain entry.
pub fn needs_typed(enc: &str) -> bool {
    same_registers(enc).map_or_else(|| may_need_typed(enc), |same| !same)
}

/// The answer without knowing the layouts: structs/unions anywhere, long double, or more arguments than both ABIs keep in
/// registers.
fn may_need_typed(enc: &str) -> bool {
    if enc.contains('{') || enc.contains('(') || enc.contains('D') {
        return true;
    }
    // count arguments: each type starts after the previous one's frame offset digits
    let mut n = 0;
    let b = enc.as_bytes();
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        if c.is_ascii_digit() {
            while i < b.len() && b[i].is_ascii_digit() {
                i += 1;
            }
            n += 1;
            continue;
        }
        if c == b'"' {
            i += 1;
            while i < b.len() && b[i] != b'"' {
                i += 1;
            }
        }
        i += 1;
    }
    // n counts the return's total size plus one offset per argument (self and _cmd included)
    n > 1 + 6
}

/// The signature of the block descriptor at `d` (BLOCK_HAS_SIGNATURE): `{reserved, size, [copy, dispose,] signature}`.
/// Whether copy and dispose are there is in the block's flags, which a stack block sets in code, so both places are
/// tried; a helper pointer is code, never a string with a block's own `@?0` in it.
fn descriptor_sig(m: &Macho, d: u64) -> Option<String> {
    if m.r64(d)? != 0 || !(16..=1 << 16).contains(&m.r64(d + 8)?) {
        return None;
    }
    [16, 32].iter().find_map(|o| {
        let s = types_at(m, m.ptr_at(d + o)?)?;
        // the return type, its size, then the block itself as argument 0
        let at = s.find("@?0")?;
        (at > 0 && s.as_bytes()[at - 1].is_ascii_digit() && s.is_ascii()).then_some(s)
    })
}

/// invoke function -> signature, for the blocks of the image whose descriptor has one. x86 code (AppKit calling an
/// NSImage drawing handler) calls `invoke` with the SysV convention, which differs for a struct by value (an NSRect:
/// memory on x86_64, d0..d3 on arm64), so these get typed entries like methods. Global blocks are found in data by
/// their layout `{isa = _NSConcreteGlobalBlock, flags, reserved, invoke, descriptor}`; stack blocks by the code that
/// fills one: `invoke` and `descriptor` stored next to each other (offsets 16 and 24 of the literal), each an address
/// made with adr or adrp+add.
pub fn block_types(m: &Macho, starts: &dyn Fn(u64) -> bool, insns: &mut dyn Iterator<Item = (u64, &crate::decode::Insn)>) -> BTreeMap<u64, String> {
    use crate::decode::{Addr, Insn, Mode};
    let mut out = BTreeMap::new();
    let mut add = |out: &mut BTreeMap<u64, String>, inv: u64, d: u64| {
        if starts(inv) {
            if let Some(s) = descriptor_sig(m, d) {
                out.entry(inv).or_insert(s);
            }
        }
    };
    for (&a, f) in &m.fixups {
        if let crate::macho::Fixup::Bind { import, .. } = f {
            if m.imports[*import].name == "__NSConcreteGlobalBlock" && m.r32(a + 8).is_some_and(|fl| fl & 1 << 30 != 0) {
                if let (Some(inv), Some(d)) = (m.ptr_at(a + 16), m.ptr_at(a + 24)) {
                    add(&mut out, inv, d);
                }
            }
        }
    }
    // what each register holds, as far as adr / adrp / add show it; stores of known addresses by (base, offset)
    let mut val = [None::<u64>; 33];
    let mut stored: Vec<(u8, i64, u64)> = vec![];
    for (a, ins) in insns {
        if starts(a) {
            val = [None; 33];
            stored.clear();
        }
        let get = |val: &[Option<u64>; 33], r: u8| if (r as usize) < val.len() { val[r as usize] } else { None };
        let put = |rn: u8, off: i64, v: Option<u64>, out: &mut BTreeMap<u64, String>, stored: &mut Vec<(u8, i64, u64)>| {
            stored.retain(|s| !(s.0 == rn && s.1 == off));
            let Some(v) = v else { return };
            for &(_, o, w) in stored.iter().filter(|s| s.0 == rn) {
                if o == off - 8 {
                    add(out, w, v);
                } else if o == off + 8 {
                    add(out, v, w);
                }
            }
            if stored.len() >= 64 {
                stored.remove(0);
            }
            stored.push((rn, off, v));
        };
        match *ins {
            Insn::Adrp { rd, imm } => {
                if (rd as usize) < val.len() {
                    val[rd as usize] = Some(((a & !0xfff) as i64 + imm) as u64)
                }
            }
            Insn::Adr { rd, imm } => {
                if (rd as usize) < val.len() {
                    val[rd as usize] = Some((a as i64 + imm) as u64)
                }
            }
            Insn::AddSubImm { sf: true, sub: false, set: false, rd, rn, imm } => {
                let v = get(&val, rn).map(|b| b + imm as u64);
                if (rd as usize) < val.len() {
                    val[rd as usize] = v;
                }
            }
            Insn::St { size: 3, rt, rn, addr: Addr::Imm { off, mode: Mode::Offset } } => put(rn, off, get(&val, rt), &mut out, &mut stored),
            Insn::Stp { sz: 3, rt, rt2, rn, off, mode: Mode::Offset } => {
                put(rn, off, get(&val, rt), &mut out, &mut stored);
                put(rn, off + 8, get(&val, rt2), &mut out, &mut stored);
            }
            Insn::Bl { .. } | Insn::Blr { .. } => {
                val = [None; 33];
                stored.clear();
            }
            _ => {
                let mut w = vec![];
                crate::cfg::writes(ins, &mut w);
                for r in w {
                    if (r as usize) < val.len() {
                        val[r as usize] = None;
                    }
                    stored.retain(|s| s.0 != r);
                }
            }
        }
    }
    out
}

/// needs_typed for a block's signature. Where that is not sure: a pointer to a struct is a plain word, so `^{...}` does not
/// count, nor does a class name (`@"NSData"`, whose D is no long double).
pub fn block_needs_typed(enc: &str) -> bool {
    if let Some(same) = same_registers(enc) {
        return !same;
    }
    let b = enc.as_bytes();
    let (mut s, mut i) = (String::new(), 0);
    while i < b.len() {
        if b[i] == b'"' {
            i += 1;
            while i < b.len() && b[i] != b'"' {
                i += 1;
            }
            i += 1;
            continue;
        }
        if b[i] == b'^' && i + 1 < b.len() && (b[i + 1] == b'{' || b[i + 1] == b'(') {
            let mut d = 0;
            i += 1;
            while i < b.len() {
                match b[i] {
                    b'{' | b'(' => d += 1,
                    b'}' | b')' => d -= 1,
                    _ => {}
                }
                i += 1;
                if d == 0 {
                    break;
                }
            }
            s.push_str("^v");
            continue;
        }
        s.push(b[i] as char);
        i += 1;
    }
    may_need_typed(&s)
}

#[cfg(test)]
mod registers {
    use super::*;

    #[test]
    fn only_what_differs_is_converted() {
        // in the same registers on both sides
        for e in [
            "v40@?0{_NSRange=QQ}8^B24",                       // enumerateRangesUsingBlock:
            "{_NSRange=QQ}40@0:8{_NSRange=QQ}16Q32",
            "v32@0:8{CGPoint=dd}16",                          // xmm0, xmm1 and d0, d1
            "{CGSize=dd}32@0:8{CGSize=\"width\"d\"height\"d}16",
            "v24@0:8{h=f}16",
            "v24@0:8{?={?=i}{?=f}}16",                        // one word with an integer in it
            "v32@0:8{?=qi}16",
            "v32@0:8{?=[4i]}16",
            "v32@0:8{?=c*}16",
            "v24@0:8^{CGContext=}16",
            "v40@0:8[4f]16[16d]24q32",                        // arrays: addresses
            "v24@0:8^{?=(?=dD)}16",
            "v24@0:8@\"NSDictionary\"16",
            "v24@0:8@?<v@?{CGRect={CGPoint=dd}{CGSize=dd}}>16",
            "v72@0:8d16d24d32d40d48d56d64",                   // seven doubles, no stack
            "v80@0:8{CGPoint=dd}16{CGPoint=dd}32{CGPoint=dd}48{CGPoint=dd}64",
            "v48@0:8Q16Q24{_NSRange=QQ}32",                   // exactly six words
        ] {
            assert_eq!(same_registers(e), Some(true), "{e}");
            assert!(!needs_typed(e) && !block_needs_typed(e), "{e}");
        }
        // in other places
        for e in [
            "v48@0:8{CGRect={CGPoint=dd}{CGSize=dd}}16",
            "{CGRect={CGPoint=dd}{CGSize=dd}}16@0:8",
            "v24@0:8{?=ff}16",                                // two floats share xmm0
            "{?=ff}16@0:8",
            "v28@0:8{?=fff}16",
            "v32@0:8{?=dq}16",                                // xmm0 and rdx, x2 and x3
            "v32@0:8{?=qd}16",
            "v32@0:8{?=df}16",
            "v32@0:8{?=ffq}16",
            "{?=qqq}16@0:8",
            "v40@0:8{?=QQQ}16",
            "v32@0:8D16",
            "v56@0:8Q16Q24Q32{_NSRange=QQ}40",                // five words taken: r9 stays free, the range goes on the stack
            "v64@0:8Q16Q24Q32{_NSRange=QQ}40Q56",             // and the next argument takes r9
            "v64@0:8Q16Q24Q32Q40Q48Q56",
            "v88@0:8d16{CGPoint=dd}24{CGPoint=dd}40{CGPoint=dd}56{CGPoint=dd}72",
        ] {
            assert_eq!(same_registers(e), Some(false), "{e}");
            assert!(needs_typed(e) && block_needs_typed(e), "{e}");
        }
        // not understood: as before
        for e in ["v24@0:8(?=qd)16", "v24@0:8{opaque}16", "v32@0:8{shared_ptr<int>=^i^v}16", "v24@0:8{?=b3b5}16", "v32@0:8{?=T}16", "v48@0:8{m=[4]}16"] {
            assert_eq!(same_registers(e), None, "{e}");
            assert!(needs_typed(e), "{e}");
        }
        assert!(!needs_typed("v32@0:8T16"));
    }
}

#[cfg(test)]
mod block_tests {
    use super::*;
    use crate::macho::{Fixup, Import};

    const CODE: u64 = 0x1_0000_0100;
    const NOP: u32 = 0xd503_201f;
    const RET: u32 = 0xd65f_03c0;

    fn put(m: &mut Macho, a: u64, b: &[u8]) {
        let o = m.off_of(a).unwrap();
        m.data[o..o + b.len()].copy_from_slice(b);
    }
    fn put64(m: &mut Macho, a: u64, v: u64) {
        put(m, a, &v.to_le_bytes());
    }

    /// A function that fills a stack block (invoke at CODE+0x20, descriptor 0x100004100 made with adrp+add, stored
    /// with one stp at the literal's offsets 16 and 24), a global block in data (invoke CODE+0x28), and their
    /// descriptors: the first without, the second with copy/dispose helpers.
    fn blocks_image() -> (Macho, BTreeMap<u64, String>) {
        let code = [
            0x1000_0108, // adr x8, CODE+0x20
            0x9000_0029, // adrp x9, 0x100004000
            0x9104_0129, // add x9, x9, #0x100
            0xa901_27e8, // stp x8, x9, [sp, #16]
            RET,
            NOP,
            NOP,
            NOP,
            RET, // CODE+0x20: the stack block's invoke
            NOP,
            RET, // CODE+0x28: the global block's invoke
        ];
        let mut m = crate::cfg::tests::image(&code);
        m.func_starts.extend([CODE + 0x20, CODE + 0x28]);
        let rect = b"B40@?0{CGRect={CGPoint=dd}{CGSize=dd}}8\0";
        let plain = b"v24@?0@\"NSData\"8^{__CFError=}16\0";
        // stack block descriptor: reserved, size, signature
        put64(&mut m, 0x1_0000_4100, 0);
        put64(&mut m, 0x1_0000_4108, 40);
        put64(&mut m, 0x1_0000_4110, 0x1_0000_4200);
        put(&mut m, 0x1_0000_4200, rect);
        // global block: isa (bound), flags (global, has signature), reserved, invoke, descriptor with copy/dispose
        m.imports.push(Import { name: "__NSConcreteGlobalBlock".into(), lib_ordinal: 1, weak: false });
        let gi = m.imports.len() - 1;
        m.fixups.insert(0x1_0000_4300, Fixup::Bind { import: gi, addend: 0 });
        put(&mut m, 0x1_0000_4308, &0x5000_0000u32.to_le_bytes());
        put64(&mut m, 0x1_0000_4310, CODE + 0x28);
        put64(&mut m, 0x1_0000_4318, 0x1_0000_4140);
        put64(&mut m, 0x1_0000_4140, 0);
        put64(&mut m, 0x1_0000_4148, 32);
        put64(&mut m, 0x1_0000_4150, CODE + 0x24); // copy helper
        put64(&mut m, 0x1_0000_4158, CODE + 0x24); // dispose helper
        put64(&mut m, 0x1_0000_4160, 0x1_0000_4280);
        put(&mut m, 0x1_0000_4280, plain);
        let p = crate::cfg::Program::build(&m);
        let b = block_types(&m, &|a| p.entry_of.contains_key(&a), &mut p.insns.iter().map(|(a, (_, i))| (*a, i)));
        (m, b)
    }

    #[test]
    fn stack_and_global_block_invokes_get_their_signatures() {
        let (_, b) = blocks_image();
        assert_eq!(b.get(&(CODE + 0x20)).map(String::as_str), Some("B40@?0{CGRect={CGPoint=dd}{CGSize=dd}}8"));
        assert_eq!(b.get(&(CODE + 0x28)).map(String::as_str), Some("v24@?0@\"NSData\"8^{__CFError=}16"));
        assert_eq!(b.len(), 2);
    }

    #[test]
    fn only_blocks_with_struct_values_are_typed() {
        // an NSRect by value: memory on x86_64, d0..d3 on arm64
        assert!(block_needs_typed("B40@?0{CGRect={CGPoint=dd}{CGSize=dd}}8"));
        assert!(!block_needs_typed("v40@?0@\"NSDictionary\"8{_NSRange=QQ}16^B32")); // rcx:rdx and x2:x3, no conversion
        // pointers to structs and class names (with a D in them) are plain words
        assert!(!block_needs_typed("v24@?0@\"NSData\"8^{__CFError=}16"));
        assert!(!block_needs_typed("v16@?0@\"STMediaStatusDomainData\"8"));
        assert!(!block_needs_typed("v44@?0@\"NSDictionary\"8Q16@\"NSString\"24B32Q36"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::macho::{Sect, Seg};

    const BASE: u64 = 0x1_0000_0000;
    const RECT: &str = "{CGRect={CGPoint=dd}{CGSize=dd}}16@0:8";
    const INIT: &str = "@48@0:8{CGRect={CGPoint=dd}{CGSize=dd}}16";

    struct Img(Vec<u8>);
    impl Img {
        fn put(&mut self, off: u64, b: &[u8]) {
            self.0[off as usize..off as usize + b.len()].copy_from_slice(b);
        }
        fn u32(&mut self, off: u64, v: u32) {
            self.put(off, &v.to_le_bytes());
        }
        fn u64(&mut self, off: u64, v: u64) {
            self.put(off, &v.to_le_bytes());
        }
        fn rel(&mut self, off: u64, to: u64) {
            self.u32(off, (to as i64 - off as i64) as i32 as u32);
        }
        /// an absolute (24-byte) list of one method
        fn abs_list(&mut self, off: u64, name: u64, types: u64, imp: u64) {
            self.u32(off, 24);
            self.u32(off + 4, 1);
            self.u64(off + 8, BASE + name);
            self.u64(off + 16, BASE + types);
            self.u64(off + 24, if imp == 0 { 0 } else { BASE + imp });
        }
    }

    /// Three functions; a class in __objc_classlist with its own list (-description); a relative list (-frame) and an
    /// absolute one in __objc_data (-initWithFrame:) that no class names, as a Swift generic class's or a Swift class
    /// with another module's superclass are; a protocol's list (no IMP) and a list whose IMP is not code.
    fn image() -> Macho {
        let mut i = Img(vec![0u8; 0x4000]);
        i.put(0x400, b"frame\0initWithFrame:\0description\0");
        let (n_frame, n_init, n_desc) = (0x400, 0x406, 0x415);
        i.put(0x500, format!("{RECT}\0{INIT}\0@16@0:8\0").as_bytes());
        let (t_rect, t_init, t_desc) = (0x500, 0x500 + RECT.len() as u64 + 1, 0x500 + (RECT.len() + INIT.len()) as u64 + 2);
        for (k, n) in [n_frame, n_init, n_desc].iter().enumerate() {
            i.u64(0x600 + 8 * k as u64, BASE + n);
        }
        // __objc_methlist: relative list, -frame at 0x140
        i.u32(0x800, 0x8000_000c);
        i.u32(0x804, 1);
        i.rel(0x808, 0x600);
        i.rel(0x80c, t_rect);
        i.rel(0x810, 0x140);
        // __objc_const
        i.abs_list(0x1000, n_desc, t_desc, 0); // a protocol's
        i.abs_list(0x1800, n_init, t_init, 0x180); // a class_ro_t's list in __objc_data
        i.abs_list(0x1080, n_frame, t_rect, 0x400); // IMP in __objc_methname
        i.abs_list(0x1200, n_desc, t_desc, 0x100);
        i.u64(0x1100 + 32, BASE + 0x1200); // class_ro_t.baseMethods
        i.u64(0x1300 + 32, BASE + 0x1100); // class.data
        i.u64(0x1400, BASE + 0x1300);
        let sect = |name: &str, off: u64, size: u64, flags: u32| Sect {
            seg: "__TEXT".into(),
            name: name.into(),
            addr: BASE + off,
            size,
            offset: off as u32,
            align: 2,
            flags,
            reserved1: 0,
            reserved2: 0,
            reserved3: 0,
        };
        let sects = vec![
            sect("__text", 0x100, 0x100, 0x8000_0400),
            sect("__objc_methname", 0x400, 0x100, 2),
            sect("__objc_methtype", 0x500, 0x100, 2),
            sect("__objc_selrefs", 0x600, 0x18, 0),
            sect("__objc_methlist", 0x800, 0x20, 0),
            sect("__objc_const", 0x1000, 0x300, 0),
            sect("__objc_classlist", 0x1400, 8, 0),
            sect("__objc_data", 0x1800, 0x100, 0),
        ];
        Macho {
            data: i.0,
            ncmds: 0,
            flags: 0,
            filetype: 2,
            cpusubtype: 0,
            segs: vec![Seg { name: "__TEXT".into(), vmaddr: BASE, vmsize: 0x4000, fileoff: 0, filesize: 0x4000, maxprot: 5, initprot: 5, flags: 0, sects }],
            cmds: vec![],
            entryoff: None,
            func_starts: vec![],
            data_in_code: vec![],
            imports: vec![],
            fixups: BTreeMap::new(),
            syms: vec![],
            indirect: vec![],
            undef_names: vec![],
            exports_trie: None,
            encrypted: false,
            base: BASE,
        }
    }

    #[test]
    fn methods_of_lists_no_class_names_get_their_encoding() {
        let m = image();
        let named = named_method_types(&m);
        assert_eq!(named.into_iter().collect::<Vec<_>>(), [(BASE + 0x100, "@16@0:8".to_string())]);
        let all = method_types(&m);
        // App Store's generic view overrides -frame: x86 calls it with objc_msgSend_stret (result address in rdi)
        assert_eq!(all.get(&(BASE + 0x140)).map(String::as_str), Some(RECT));
        assert_eq!(all.get(&(BASE + 0x180)).map(String::as_str), Some(INIT));
        assert!(needs_typed(&all[&(BASE + 0x140)]) && needs_typed(&all[&(BASE + 0x180)]));
        // the protocol's list and the one pointing outside code add nothing
        assert_eq!(all.len(), 3, "{all:?}");
        let sels: Vec<_> = unnamed_method_lists(&m).into_iter().map(|(_, _, s)| s).collect();
        assert_eq!(sels, ["frame", "description", "initWithFrame:"]);
    }
}
