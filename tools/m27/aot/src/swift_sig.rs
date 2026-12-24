//! Where the arguments of an imported Swift function go beyond the registers, from its mangled name.
//!
//! Both swiftcc conventions hand out registers in argument order: x0..x7 and v0..v7 on arm64, six integer registers and
//! xmm0..xmm7 on x86_64. What is left goes to the stack: arm64 (Apple's variant) packs it at its natural alignment,
//! x86_64 gives each value 8 bytes. The generic bridge copies whole words, which is right only while every value there is
//! 8 bytes wide.
//!
//! A type reaches the registers in pieces ("explosion"): a struct goes field by field, with neighbouring integers in one
//! 8-byte unit merged; more than four pieces, or a layout the caller can't know (generic, an `any P`, a struct of a
//! library built for library evolution that isn't @frozen), and the call passes an address instead.
//!
//! The layout of a type from a library without a public interface is unknown. Then the call sites decide, or nothing:
//! of all layouts such types could have, the ones that account for the stores a caller makes into its outgoing area are
//! kept, and the call is marshalled only if they agree.

use crate::swift_demangle::{demangle, path, Note, N};
use crate::swift_private_db as private;
use crate::swift_types_db as db;
use std::collections::{BTreeSet, HashMap};

/// One value in a register or on the stack: its size, and whether it is a floating-point number.
pub type Piece = (u8, bool);
/// (x86 stack slot, arm stack offset or REG + n for xn, size), as aot_call_swiftpk reads it.
pub type Layout = Vec<(u16, u16, u16)>;
pub const REG: u16 = 0xff00;

#[derive(Debug, Clone, PartialEq)]
pub enum Arg {
    Is(Piece),
    /// one of these
    OneOf(Vec<Vec<Piece>>),
    /// an address, most likely, or these
    Either(Vec<Piece>),
    /// a type of unknown layout
    Unknown(String),
    /// a type its library's public interface doesn't mark @frozen, or doesn't show at all: an address, unless the calls say
    /// otherwise
    Address(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Sig {
    pub args: Vec<Arg>,
    /// words that may follow: type metadata and witness tables of a generic function
    pub tail: u16,
}

/// A type's layout: known fields (offset, size, floating point), only its address, or not known.
#[derive(Debug, Clone, PartialEq)]
enum Lay {
    Is { fields: Vec<(u32, u32, bool)>, size: u32, align: u32, spare: u32 },
    Address,
    OneOf(Vec<Vec<Piece>>),
    /// an address or this, depending on whether its library may still change the type
    Either(Box<Lay>),
    Unknown(String),
}

/// A layout from letters: p a pointer to an object (or anything with many invalid values), q a plain address (0 is its
/// only invalid value), w l h c integers of 8, 4, 2 and 1 bytes, b a Bool, d f floating-point numbers.
fn letters(s: &str) -> Lay {
    let (mut fields, mut at, mut align, mut spare) = (vec![], 0u32, 1, 0);
    for c in s.chars() {
        let (z, fp, x) = match c {
            'p' => (8, false, 1 << 30),
            'q' => (8, false, 1),
            'w' => (8, false, 0),
            'l' => (4, false, 0),
            'h' => (2, false, 0),
            'c' => (1, false, 0),
            'b' => (1, false, 254),
            'd' => (8, true, 0),
            'f' => (4, true, 0),
            _ => return Lay::Unknown(format!("letter {c}")),
        };
        at = at.next_multiple_of(z);
        fields.push((at, z, fp));
        at += z;
        align = align.max(z);
        spare = spare.max(x);
    }
    Lay::Is { fields, size: at, align, spare }
}

fn join(parts: Vec<Lay>) -> Lay {
    let (mut fields, mut at, mut al, mut sp) = (vec![], 0u32, 1, 0);
    let mut unknown = None;
    for p in parts {
        match p {
            Lay::Is { fields: f, size, align, spare } => {
                at = at.next_multiple_of(align);
                fields.extend(f.into_iter().map(|(o, z, fp)| (at + o, z, fp)));
                at += size;
                al = al.max(align);
                sp = sp.max(spare);
            }
            Lay::Address => return Lay::Address,
            Lay::OneOf(_) | Lay::Either(_) => unknown = Some("a protocol or an undecided type in a tuple".into()),
            Lay::Unknown(s) => unknown = Some(s),
        }
    }
    unknown.map_or(Lay::Is { fields, size: at, align: al, spare: sp }, Lay::Unknown)
}

/// An Optional: nil is one of the payload's invalid values, or a byte behind it. The payload goes as whole numbers.
fn optional(l: Lay) -> Lay {
    if let Lay::Either(l) = l {
        return Lay::Either(Box::new(optional(*l)));
    }
    let Lay::Is { size, align, spare, .. } = l else { return l };
    let mut fields: Vec<_> = (0..size.div_ceil(8)).map(|k| (8 * k, (size - 8 * k).min(8), false)).collect();
    let mut size = size;
    if spare == 0 {
        fields.push((size, 1, false));
        size += 1;
    }
    Lay::Is { fields, size, align, spare: if spare == 0 { 254 } else { spare - 1 } }
}

/// `any P & Q` as a value: an address if it can hold anything, else the object and a witness table per Swift protocol.
fn existential(protos: &[crate::swift_demangle::P], object: bool) -> Lay {
    let names: Vec<String> = protos.iter().map(|p| path(p)).filter(|p| p != "Swift.Sendable" && p != "Swift.Copyable").collect();
    if !object && names == ["Swift.Error"] {
        return letters("p");
    }
    let tables = names.iter().filter(|n| !n.starts_with("__C.")).count();
    let whole = letters(&"p".repeat(1 + tables));
    let bound = |n: &String| match n.split_once('.') {
        Some(("__C", _)) => Some(true),
        _ if db::OBJECT_PROTOCOLS.binary_search(&n.as_str()).is_ok() => Some(true),
        Some((m, _)) if m == "Swift" || db::RESILIENT.binary_search(&m).is_ok() => Some(false),
        _ if private::OBJECT_PROTOCOLS.binary_search(&n.as_str()).is_ok() => Some(true),
        _ if private::VALUE_PROTOCOLS.binary_search(&n.as_str()).is_ok() => Some(false),
        _ => None,
    };
    let b: Vec<_> = names.iter().map(bound).collect();
    if object || b.contains(&Some(true)) {
        whole
    } else if b.contains(&None) {
        Lay::OneOf(vec![vec![(8, false)], vec![(8, false); 1 + tables]])
    } else {
        Lay::Address
    }
}

fn lay(t: &N) -> Lay {
    match t {
        N::Nominal('C', ..) | N::Builtin(_) => letters("p"),
        N::Nominal(..) => named(&path(t), &[]),
        N::Bound(n, args) => match &**n {
            N::Nominal('C', ..) => letters("p"),
            n => named(&path(n), args),
        },
        N::Tuple(v) => join(v.iter().map(|t| lay(t)).collect()),
        N::Existential(p, object) => existential(p, *object),
        N::Func('c', ..) => letters("pq"),
        N::Func(..) => letters("p"),
        N::Metatype(_) => letters("p"),
        N::ExistentialMetatype(t) => match &**t {
            N::Existential(p, _) => letters(&"p".repeat(1 + p.iter().filter(|p| !path(p).starts_with("__C.")).count())),
            _ => letters("p"),
        },
        N::Generic => Lay::Address,
        _ => Lay::Unknown(format!("{t:?}")),
    }
}

fn named(name: &str, args: &[crate::swift_demangle::P]) -> Lay {
    let l = match name {
        "Swift.Optional" if args.len() == 1 => return optional(lay(&args[0])),
        "Swift.Range" | "Swift.ClosedRange" if args.len() == 1 => return join(vec![lay(&args[0]), lay(&args[0])]),
        "Swift.Bool" => "b",
        "Swift.Int" | "Swift.UInt" | "Swift.Int64" | "Swift.UInt64" => "w",
        "Swift.Int32" | "Swift.UInt32" | "Swift.Unicode.Scalar" => "l",
        "Swift.Int16" | "Swift.UInt16" => "h",
        "Swift.Int8" | "Swift.UInt8" => "c",
        "Swift.Double" => "d",
        "Swift.Float" => "f",
        "Swift.String" | "Swift.Character" => "wp",
        "Swift.Substring" => "wwwp",
        "Swift.Array" | "Swift.ContiguousArray" | "Swift.Dictionary" | "Swift.Set" | "Swift.Unmanaged" | "Swift.Task" => "p",
        "Swift.ArraySlice" => "pqww",
        "Swift.Duration" => "ww",
        "Swift.ObjectIdentifier" | "Swift.OpaquePointer" | "Swift.UnsafePointer" | "Swift.UnsafeMutablePointer" => "q",
        "Swift.AutoreleasingUnsafeMutablePointer" | "Swift.UnsafeRawPointer" | "Swift.UnsafeMutableRawPointer" => "q",
        "Swift.UnsafeBufferPointer" | "Swift.UnsafeMutableBufferPointer" => "ww",
        "Swift.UnsafeRawBufferPointer" | "Swift.UnsafeMutableRawBufferPointer" => "ww",
        "Swift.StaticString" => "wwc",
        "Swift.AnyHashable" => return Lay::Address,
        _ if private_type(name).is_some() => match private_type(name).unwrap() {
            "@" => return Lay::Address,
            l if l.starts_with('~') => return Lay::Either(Box::new(letters(&l[1..]))),
            l => l,
        },
        _ => match db::TYPES.binary_search_by(|e| e.0.cmp(name)) {
            Ok(i) => db::TYPES[i].1,
            // a type of a library with a public interface that doesn't say @frozen
            Err(_) => match name.split_once('.') {
                Some((m, _)) if m != "Swift" && db::RESILIENT.binary_search(&m).is_ok() => return Lay::Address,
                _ => return Lay::Unknown(name.into()),
            },
        },
    };
    if l == "?" { Lay::Unknown(name.into()) } else { letters(l) }
}

/// What the metadata of a library without a public interface says about a type (gen_swift_private_types.py).
fn private_type(name: &str) -> Option<&'static str> {
    private::TYPES.binary_search_by(|e| e.0.cmp(name)).ok().map(|i| private::TYPES[i].1)
}

/// The structs, enums and protocols in the types of the functions `names`, one a line
/// for gen_swift_private_types.py: V, O or P and the path.
pub fn types_in<'a>(names: impl Iterator<Item = &'a str>) -> BTreeSet<String> {
    fn walk(n: &N, out: &mut BTreeSet<String>) {
        match n {
            N::Nominal(k @ ('V' | 'O' | 'P'), c, _) if !path(n).contains('?') && !path(c).starts_with("__C") => {
                out.insert(format!("{k} {}", path(n)));
            }
            N::Bound(n, v) => {
                walk(n, out);
                v.iter().for_each(|n| walk(n, out));
            }
            N::Tuple(v) | N::Existential(v, _) => v.iter().for_each(|n| walk(n, out)),
            N::Func(_, a, b, _) => {
                walk(a, out);
                walk(b, out);
            }
            N::Metatype(n) | N::ExistentialMetatype(n) | N::InOut(n) | N::Extension(n) | N::Accessor(_, n) | N::Static(n) | N::Thunk(n) => walk(n, out),
            N::Entity(_, c, t, _) => {
                walk(c, out);
                walk(t, out);
            }
            _ => {}
        }
    }
    let mut out = BTreeSet::new();
    for n in names {
        if let Some(n) = demangle(n) {
            walk(&n, &mut out);
        }
    }
    out
}

/// The type that makes `t` an address only because nothing says it is @frozen.
fn guessed(t: &N) -> Option<String> {
    let name = match t {
        N::Bound(n, args) if path(n) == "Swift.Optional" && args.len() == 1 => return guessed(&args[0]),
        N::Bound(n, _) if !matches!(**n, N::Nominal('C', ..)) => path(n),
        N::Nominal(k, ..) if *k != 'C' => path(t),
        _ => return None,
    };
    let unlisted = db::TYPES.binary_search_by(|e| e.0.cmp(&name)).is_err() && private_type(&name).is_none();
    let resilient = name.split_once('.').is_some_and(|(m, _)| m != "Swift" && db::RESILIENT.binary_search(&m).is_ok());
    (unlisted && resilient).then_some(name)
}

/// The pieces a known layout is passed in.
fn explode(l: Lay) -> Arg2 {
    let fields = match l {
        Lay::Is { fields, .. } => fields,
        Lay::Address => return Ok(vec![(8, false)]),
        Lay::OneOf(v) => return Err(Arg::OneOf(v)),
        Lay::Either(l) => {
            let v = explode(*l)?;
            return if v == [(8, false)] { Ok(v) } else { Err(Arg::Either(v)) };
        }
        Lay::Unknown(s) => return Err(Arg::Unknown(s)),
    };
    let mut out: Vec<Piece> = vec![];
    let mut i = 0;
    while i < fields.len() {
        let (from, z, fp) = fields[i];
        let mut end = from + z;
        i += 1;
        while !fp && i < fields.len() && !fields[i].2 && fields[i].0 / 8 == from / 8 {
            end = fields[i].0 + fields[i].1;
            i += 1;
        }
        // the smallest aligned unit that holds the merged bytes
        let mut unit = 1;
        while from / unit * unit + unit < end {
            unit *= 2;
        }
        out.push((unit as u8, fp));
    }
    Ok(if out.len() > 4 { vec![(8, false)] } else { out })
}
type Arg2 = Result<Vec<Piece>, Arg>;

fn param(t: &N, out: &mut Vec<Arg>) {
    match t {
        N::Tuple(v) => v.iter().for_each(|t| param(t, out)),
        N::InOut(_) => out.push(Arg::Is((8, false))),
        // the type of a struct or enum is known without a value
        N::Metatype(t) => match &**t {
            N::Nominal('C', ..) | N::Generic => out.push(Arg::Is((8, false))),
            N::Nominal('V' | 'O', ..) => {}
            N::Bound(n, _) if matches!(**n, N::Nominal('V' | 'O', ..)) => {}
            N::Bound(..) => out.push(Arg::Is((8, false))),
            t => out.push(Arg::Unknown(format!("type of {t:?}"))),
        },
        t => match explode(lay(t)) {
            Ok(v) if v == [(8, false)] && guessed(t).is_some() => out.push(Arg::Address(guessed(t).unwrap())),
            Ok(v) => out.extend(v.into_iter().map(Arg::Is)),
            Err(a) => out.push(a),
        },
    }
}

/// What the function an import names takes, in order. None: not a plain Swift function.
pub fn signature(name: &str) -> Option<Sig> {
    let n = demangle(name)?;
    let (mut n, mut is_static, mut acc, mut thunk) = (&n, false, None, 0);
    loop {
        n = match &**n {
            N::Static(e) => {
                is_static = true;
                e
            }
            N::Accessor(k, e) => {
                acc = Some(*k);
                e
            }
            N::Thunk(e) => {
                thunk = 2;
                e
            }
            _ => break,
        }
    }
    let N::Entity(kind, ctx, t, generic) = &**n else { return None };
    let (params, result, notes): (&N, &N, &[Note]) = match &**t {
        N::Func(_, p, r, notes) if *kind != 'v' => (p, r, notes),
        t => (&N::Empty, t, &[]),
    };
    if notes.contains(&Note::Async) {
        return None;
    }
    let mut args = vec![];
    // two or more results that go to memory: their addresses come first (a single one is in x8 and rax)
    if let N::Tuple(v) = result {
        if !matches!(acc, Some('s' | 'M' | 'r')) {
            let l: Vec<Lay> = v.iter().map(|t| lay(t)).collect();
            let sure = l.iter().filter(|l| **l == Lay::Address).count();
            let may = l.iter().filter(|l| matches!(l, Lay::Unknown(_) | Lay::OneOf(_) | Lay::Either(_))).count();
            let words = |n: usize| if n > 1 { vec![(8, false); n] } else { vec![] };
            if may > 0 && sure + may > 1 {
                args.push(Arg::OneOf((sure..=sure + may).map(words).collect()));
            } else {
                args.extend(words(sure).into_iter().map(Arg::Is));
            }
        }
    }
    match acc {
        Some('M' | 'r') => args.push(Arg::Is((8, false))),
        Some('s') => param(result, &mut args),
        _ => {}
    }
    if *params != N::Empty {
        param(params, &mut args);
    }
    // a struct's method takes the struct's own pieces last, unless it changes it: then its address is in x20, as an
    // object always is
    let of = if let N::Extension(e) = &**ctx { e } else { ctx };
    if !is_static && !matches!(kind, 'C' | 'c') && !matches!(acc, Some('s' | 'M')) && matches!(**of, N::Nominal('V' | 'O' | 'a', ..) | N::Bound(..)) {
        match lay(of) {
            Lay::Address => {}
            l => match explode(l) {
                Ok(v) => args.push(Arg::OneOf(vec![v, vec![]])),
                Err(a) => args.push(a),
            },
        }
    }
    let throws = notes.contains(&Note::Throws) as u16;
    Some(Sig { args, tail: 4 + thunk + throws + (*generic).min(16) as u16 })
}

/// The least and the most stack words a call of `name` can have; (0, 0) for what isn't a plain Swift function.
pub fn stack_words(name: &str) -> (u32, u32) {
    if !name.trim_start_matches('_').starts_with("$s") {
        return (0, 0);
    }
    let Some(s) = signature(name) else { return (0, 0) };
    let most = |a: &Arg| match a {
        Arg::Is(_) | Arg::Address(_) => 1,
        Arg::OneOf(v) => v.iter().map(|v| v.len()).max().unwrap_or(0),
        Arg::Either(v) => v.len().max(1),
        // more than four pieces and it goes by address
        Arg::Unknown(_) => 4,
    };
    let sure = Sig { args: s.args.iter().filter(|a| matches!(a, Arg::Is(_) | Arg::Address(_))).cloned().collect(), tail: 0 };
    let least = named_layout(&sure).0.iter().filter(|e| e.1 < REG).map(|e| (e.1 + e.2).div_ceil(8)).max().unwrap_or(0);
    if sure.args.len() == s.args.len() {
        // only a generic function's metadata may follow
        return (least as u32, least as u32 + s.tail as u32);
    }
    (least as u32, (s.args.iter().map(most).sum::<usize>() + s.tail as usize).saturating_sub(8) as u32)
}

/// A layout gen_swiftpk.py read from the first 2 KiB of a callee can lack arguments that are read later. The calls store
/// all of them: if counting their stores off gives every argument of `table` its slot, the rest have theirs too. None:
/// nothing to add, or it doesn't come out even.
pub fn complete(table: &[(u16, u16, u16)], sites: &[Site]) -> Option<Layout> {
    let mut at = std::collections::BTreeMap::new();
    for s in sites.iter().flat_map(|s| &s.stores) {
        // a pair in one store is two words
        for (off, size) in (s.off..s.off + s.size).step_by(8).map(|o| (o, s.size.min(8))) {
            let e = at.entry(off).or_insert(size);
            *e = size.min(*e);
        }
    }
    for &(_, off, size) in table.iter().filter(|e| e.1 < REG) {
        at.insert(off, size);
    }
    let l: Layout = at.into_iter().zip(2..).map(|((off, size), slot)| (slot, off, size)).collect();
    let even = l.windows(2).all(|w| w[0].1 + w[0].2 <= w[1].1) && l.iter().all(|e| e.1 % e.2 == 0);
    (even && l.len() > table.len() && table.iter().all(|e| e.1 >= REG || l.contains(e))).then_some(l)
}

/// A store into the outgoing area before a call.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Store {
    pub off: u16,
    pub size: u16,
    /// zero or a constant, which may cover several arguments
    pub fixed: bool,
    pub fp: bool,
}

/// What the code before one call shows.
#[derive(Debug, Clone, Default)]
pub struct Site {
    pub stores: Vec<Store>,
    /// it sets v7: only then can FP arguments be on the stack
    pub v7: bool,
}

/// Whether what the caller stores can be the argument of `size` bytes at `off`: a store of its own, or a wider one of a
/// constant or a pair of words. `merged`: also part of a wider one, as when it copies neighbouring Bools at once.
fn covered(st: &[Store], off: u16, size: u16, merged: bool) -> bool {
    st.iter().any(|s| s.off <= off && off + size <= s.off + s.size && (s.fixed || merged || (s.off, s.size) == (off, size) || (s.size > 8 && size == 8)))
}

struct Solve<'a> {
    sig: &'a Sig,
    /// None: every type is known, nothing to check
    st: Option<&'a Site>,
    /// arguments of known types may share a store
    merged: bool,
    memo: HashMap<At, Found>,
}

/// Layouts, each with how many of its entries at the end stand for what comes after the arguments.
type Found = BTreeSet<(Layout, usize)>;

/// Where the next argument would go: which one, integer and FP registers used, the arm offset and the x86 slot.
type At = (usize, u8, u8, u16, u16);

const MAX_LAYOUTS: usize = 16;

impl Solve<'_> {
    /// Places one value. None: the caller doesn't store it.
    fn place(&self, at: &mut At, (z, fp): Piece, known: bool, out: &mut Layout) -> Option<()> {
        let z = z as u16;
        if fp {
            if at.2 < 8 {
                at.2 += 1;
                return Some(());
            }
        } else if at.1 < 8 {
            at.1 += 1;
            if at.1 > 6 {
                out.push((at.4, REG + at.1 as u16 - 1, 8));
                at.4 += 1;
            }
            return Some(());
        }
        let off = at.3.next_multiple_of(z);
        if self.st.is_some_and(|s| !covered(&s.stores, off, z, known && self.merged) || fp && !known && !s.v7) {
            return None;
        }
        out.push((at.4, off, z));
        *at = (at.0, at.1, at.2, off + z, at.4 + 1);
        Some(())
    }

    fn rest(&mut self, at: At) -> Found {
        if let Some(r) = self.memo.get(&at) {
            return r.clone();
        }
        let mut found = BTreeSet::new();
        let sig = self.sig;
        match sig.args.get(at.0) {
            None => {
                let mut l = vec![];
                let mut off = at.3.next_multiple_of(8);
                let (mut n, mut slot) = (at.1, at.4);
                for _ in 0..sig.tail {
                    if n < 8 {
                        n += 1;
                        if n > 6 {
                            l.push((slot, REG + n as u16 - 1, 8));
                            slot += 1;
                        }
                    } else {
                        l.push((slot, off, 8));
                        off += 8;
                        slot += 1;
                    }
                }
                let n = l.len();
                found.insert((l, n));
            }
            Some(Arg::Is(p)) => self.with(at, &[*p], &mut found),
            Some(Arg::OneOf(v)) => v.iter().for_each(|v| self.with(at, v, &mut found)),
            Some(Arg::Either(v)) => [&[(8, false)][..], v].iter().for_each(|v| self.with(at, v, &mut found)),
            Some(Arg::Address(_)) => self.with(at, &[(8, false)], &mut found),
            Some(Arg::Unknown(_)) => self.any(at, 4, vec![], &mut found),
        }
        self.memo.insert(at, found.clone());
        found
    }

    fn with(&mut self, mut at: At, v: &[Piece], found: &mut Found) {
        let mut head = vec![];
        if v.iter().all(|p| self.place(&mut at, *p, true, &mut head).is_some()) {
            self.on(at, head, found);
        }
    }

    fn on(&mut self, mut at: At, head: Layout, found: &mut Found) {
        at.0 += 1;
        for (l, tail) in self.rest(at) {
            if found.len() <= MAX_LAYOUTS {
                found.insert((head.iter().copied().chain(l).collect(), tail));
            }
        }
    }

    /// Every way up to `left` more pieces of an unknown type can go. In registers their width doesn't matter.
    fn any(&mut self, at: At, left: u8, head: Layout, found: &mut Found) {
        self.on(at, head.clone(), found);
        if left == 0 {
            return;
        }
        for p in [(8, false), (4, false), (2, false), (1, false), (8, true), (4, true)] {
            if p.0 < 8 && (if p.1 { at.2 < 8 } else { at.1 < 8 }) {
                continue;
            }
            let (mut a, mut h) = (at, head.clone());
            if self.place(&mut a, p, false, &mut h).is_some() {
                self.any(a, left - 1, h, found);
            }
        }
    }
}

/// True if copying x6, x7 and the arm stack word by word does the same.
fn plain(l: &Layout) -> bool {
    l.iter().all(|&(slot, off, z)| z == 8 && off == if slot < 2 { REG + 6 + slot } else { 8 * (slot - 2) })
}

/// A caller stores a value inside the arguments where the layout has none, or one that the arguments sharing it don't
/// fill: the layout is wrong. The area is a multiple of 16 bytes, so nothing else is kept behind the last one there.
fn stray(l: &Layout, tail: usize, st: &[Store]) -> bool {
    let args: Vec<_> = l[..l.len() - tail].iter().filter(|e| e.1 < REG).collect();
    let end = args.iter().map(|e| e.1 + e.2).max().unwrap_or(0).next_multiple_of(16);
    let known = |s: &Store| {
        let inside: Vec<_> = args.iter().filter(|e| e.1 < s.off + s.size && s.off < e.1 + e.2).collect();
        let at = l.iter().any(|e| e.1 == s.off);
        if s.fixed { !inside.is_empty() || at } else { at && (inside.len() < 2 || inside.iter().map(|e| e.2).sum::<u16>() == s.size) }
    };
    st.iter().any(|s| s.off < end && !known(s))
}

#[derive(Debug, Clone, PartialEq)]
pub enum Answer {
    /// the generic bridge does it right
    Plain,
    Packed(Layout),
    /// not known: the types that stand in the way
    Open(Vec<String>),
}

/// What the name alone says.
pub fn from_name(sig: &Sig) -> Answer {
    let unknown: Vec<String> = sig.args.iter().filter_map(|a| if let Arg::Unknown(s) = a { Some(s.clone()) } else { None }).collect();
    let few = |p: &[Piece]| p.iter().filter(|p| !p.1).count();
    if !unknown.is_empty() || sig.args.iter().any(|a| matches!(a, Arg::Either(_)) || matches!(a, Arg::OneOf(v) if v.len() != 2 || !v[1].is_empty())) {
        // four pieces at most each: with room left in the registers none of it matters
        let (mut n, mut fp) = (0, 0);
        for a in &sig.args {
            let (i, f) = match a {
                Arg::Is(p) => (few(&[*p]), 1 - few(&[*p])),
                Arg::OneOf(v) => (v.iter().map(|v| few(v)).max().unwrap_or(0), v.iter().map(|v| v.len() - few(v)).max().unwrap_or(0)),
                Arg::Either(v) => (few(v).max(1), v.len() - few(v)),
                Arg::Unknown(_) => (4, 4),
                Arg::Address(_) => (1, 0),
            };
            n += i;
            fp += f;
        }
        return if n <= 8 && fp <= 8 { Answer::Plain } else { Answer::Open(unknown) };
    }
    let l = named_layout(sig).0;
    if plain(&l) { Answer::Plain } else { Answer::Packed(l) }
}

/// The layout when every type is known, and how many of its entries are the tail.
fn named_layout(sig: &Sig) -> (Layout, usize) {
    // a method that may or may not change its struct: the struct's pieces come last, and reading them does no harm
    let args = sig.args.iter().flat_map(|a| if let Arg::OneOf(v) = a { v[0].iter().map(|p| Arg::Is(*p)).collect() } else { vec![a.clone()] }).collect();
    let sig = Sig { args, tail: sig.tail };
    let l = Solve { sig: &sig, st: None, merged: false, memo: HashMap::new() }.rest((0, 0, 0, 0, 0)).pop_first().unwrap();
    l
}

/// The caller stores a narrow value among the arguments where the layout has none that narrow: the layout is wrong. Wider
/// stores say nothing, a caller may keep something of its own there.
fn refuted((l, tail): &(Layout, usize), st: &[Store]) -> bool {
    let args: Vec<_> = l[..l.len() - tail].iter().filter(|e| e.1 < REG).collect();
    let end = args.iter().map(|e| e.1 + e.2).max().unwrap_or(0).next_multiple_of(8);
    st.iter().any(|s| s.size < 8 && s.off < end && !args.iter().any(|e| s.off <= e.1 && e.1 + e.2 <= s.off + s.size))
}

/// What the name and the stores before its calls say together.
pub fn from_calls(sig: &Sig, sites: &[Site]) -> Answer {
    match settle(sig, sites) {
        // the calls allow more than one layout: the likely one, if it is among them
        Answer::Open(v) if sig.args.iter().any(|a| matches!(a, Arg::Either(_))) => {
            let args = sig.args.iter().map(|a| if let Arg::Either(_) = a { Arg::Is((8, false)) } else { a.clone() }).collect();
            let sig = Sig { args, tail: sig.tail };
            let told = |l: &Layout| sites.iter().all(|s| l.iter().filter(|e| e.1 < REG).all(|e| covered(&s.stores, e.1, e.2, true)));
            match settle(&sig, sites) {
                Answer::Packed(l) if told(&l[..l.len() - (sig.tail as usize).min(l.len())].to_vec()) => Answer::Packed(l),
                Answer::Plain => Answer::Plain,
                _ => Answer::Open(v),
            }
        }
        a => a,
    }
}

fn settle(sig: &Sig, sites: &[Site]) -> Answer {
    let mut all: Option<Layout> = None;
    let guesses = || sig.args.iter().filter_map(|a| if let Arg::Address(s) = a { Some(s.clone()) } else { None });
    let (open, sigs) = match from_name(sig) {
        Answer::Open(v) => (Answer::Open(v), vec![sig.clone()]),
        a => {
            let l = named_layout(sig);
            if !sites.iter().any(|s| refuted(&l, &s.stores)) {
                return a;
            }
            // one type taken for an address isn't one (ActivityKit's ActivityProtectionType is a byte)
            let without = |i: usize| {
                let mut sig = sig.clone();
                let Arg::Address(s) = &sig.args[i] else { return None };
                sig.args[i] = Arg::Unknown(s.clone());
                Some(sig)
            };
            (Answer::Open(guesses().collect()), (0..sig.args.len()).filter_map(without).collect())
        }
    };
    for st in sites {
        // one store for several arguments only where one store each explains nothing
        let mut fit = vec![];
        for merged in [false, true] {
            for sig in &sigs {
                let found = Solve { sig, st: Some(st), merged, memo: HashMap::new() }.rest((0, 0, 0, 0, 0));
                if found.len() > MAX_LAYOUTS {
                    return open;
                }
                fit.extend(found.into_iter().filter(|(l, tail)| !stray(l, *tail, &st.stores)));
            }
            if !fit.is_empty() {
                break;
            }
        }
        // with a Bool or another narrow value among the stores, a layout whose arguments are all of them is right, and
        // one that leaves some to chance is not
        let all_of_them = |(l, tail): &(Layout, usize)| {
            let args = &l[..l.len() - tail];
            st.stores.iter().any(|s| s.size < 8) && st.stores.iter().all(|s| args.iter().any(|e| e.1 == s.off))
        };
        if fit.iter().any(all_of_them) {
            fit.retain(all_of_them);
        }
        for (l, _) in fit {
            // the same words, one of them with fewer behind
            all = Some(match all.take() {
                None => l,
                Some(a) if l.starts_with(&a) => l,
                Some(a) if a.starts_with(&l) || plain(&a) && plain(&l) => a,
                _ => return open,
            });
        }
    }
    match all {
        None => open,
        Some(l) if plain(&l) => Answer::Plain,
        Some(l) => Answer::Packed(l),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lay_of(name: &str) -> Layout {
        match from_name(&signature(name).unwrap()) {
            Answer::Packed(l) => l,
            a => panic!("{name}: {a:?}"),
        }
    }
    fn st(v: &[(u16, u16)]) -> Site {
        Site { stores: v.iter().map(|&(off, size)| Store { off, size, fixed: false, fp: false }).collect(), v7: false }
    }
    const BAR: &str = "_$s8SkyLight22SLSMenuBarAgentManagerC8MenuBarsV0gD0V24frontmostAppConnectionID05spaceL007displayL010appearance15fullScreenSpace6active19selectedTitleBounds14appleLogoWidth011imageWindowL08revealed14revealDuration013hasHiddenUserrD00pq16AppearanceOnUserR017rightToLeftLayoutAGs6UInt32V_s6UInt64VSSSo18SLSAppearanceThemeVS2bSaySo6CGRectVG12CoreGraphics7CGFloatVAWSbA5_S3bSgtcfC";

    /// SkyLight's MenuBar.init (MenuBarAgent's bar stayed hidden): a window ID and four Bools in one arm word. The theme's
    /// type is private, so the name isn't enough, and the call settles it.
    #[test]
    fn menu_bar_from_its_call() {
        let s = signature(BAR).unwrap();
        assert_eq!(from_name(&s), Answer::Open(vec!["__C.SLSAppearanceTheme".into()]));
        let Answer::Packed(l) = from_calls(&s, &[st(&[(0, 4), (4, 1), (5, 1), (6, 1), (7, 1)])]) else { panic!() };
        assert_eq!(l[..7], [(0, REG + 6, 8), (1, REG + 7, 8), (2, 0, 4), (3, 4, 1), (4, 5, 1), (5, 6, 1), (6, 7, 1)]);
        // no stores seen, or ones that fit no layout: no guess
        assert!(matches!(from_calls(&s, &[st(&[])]), Answer::Open(_)));
        assert!(matches!(from_calls(&s, &[st(&[(0, 8), (8, 8)])]), Answer::Open(_)));
    }

    /// Structs of a library without an interface, passed in registers and by address, with five narrow values behind them.
    /// "Everything but the last Bool is in registers" fits the first store alone.
    #[test]
    fn every_store_counts() {
        let s = signature("$s2PS3ownyySi_S2iAA4PairVAA3BigVAA5ThreeVADSbs6UInt16Vs5Int32VSSSbtF").unwrap();
        let Answer::Packed(l) = from_calls(&s, &[st(&[(0, 1), (2, 2), (4, 4), (8, 8), (16, 8), (24, 1)])]) else { panic!() };
        assert_eq!(l[2..8], [(2, 0, 1), (3, 2, 2), (4, 4, 4), (5, 8, 8), (6, 16, 8), (7, 24, 1)]);
    }

    /// modelmanagerd. Names long enough to refer to their 27th part (`A_`). RequestMetadata.init: three Bools and a UInt32
    /// packed in 12 bytes; copied as words, it crashed at every request. AppleIntelligenceInferenceEvent.init: up to 40
    /// words, and its calls only show the stores of three.
    #[test]
    fn model_manager() {
        let s = signature("$s20ModelManagerServices15RequestMetadataV17loggingIdentifier10clientData4UUID9sessionID16requiredAssetIDs21excludedResourceTypes11isInference0S6Stream0s5InputU0010subrequestL003allV8Streamed07useCaseL022priorityOverrideReasonACSS_AA06ClientI0V10FoundationAFVAA14UUIDIdentifierVyAA7SessionCGShySSGSgA_S3bs6UInt32VSbSSAA0D22PriorityOverrideReasonOSgtcfC").unwrap();
        let Answer::Packed(l) = from_calls(&s, &[st(&[(0, 1), (1, 1), (4, 4), (8, 1), (16, 8), (24, 8), (32, 8), (224, 8), (232, 8)])]) else { panic!() };
        assert_eq!(l[2..9], [(2, 0, 1), (3, 1, 1), (4, 4, 4), (5, 8, 1), (6, 16, 8), (7, 24, 8), (8, 32, 8)]);
        let n = "$s26AppleIntelligenceReporting0aB14InferenceEventV9subsystem17sessionIdentifier04stepH0017invocationRequestH006clientkH0012modelManagerkH06errors07useCaseH0013additionalUseQ11Identifiers015requestorBundleH0010onBehalfOfvH0017inferenceProviderH015requestPriority05assetvH06assets8metadata11spanContext9timestamp18monotonicTimestampACSS_10Foundation4UUIDVSgSSSgAA14UUIDIdentifierVSgA2ZSayAA0aB5Error_pGAA0absQ0VSgSayA6_GA_A_A_AA0K8PriorityOSgA_SayAA0aB5AssetVGAA0abC8MetadataOSgAA0abC11SpanContextVSgAW4DateVSg0B15PlatformLibrary18MonotonicTimestampVSgtcfC";
        let (least, most) = stack_words(n);
        assert!(least >= 11 && most > crate::bridge::STACK_WORDS, "{least} {most}");
        assert_eq!(stack_words("_swift_retain"), (0, 0));
    }

    /// Reminders' ListInfo.init with a table that lacks the second half of a String? and the last argument (as the real one
    /// did until its generator counted 16-byte loads right).
    #[test]
    fn table_completed_by_the_calls() {
        let (n, pk) = crate::swiftpk_db::SWIFT_PK.iter().find(|e| e.0.contains("TTRRemindersListViewModelC0D4InfoV")).unwrap();
        let pk: &[_] = &pk.iter().filter(|e| e.0 != 13 && e.0 != 23).copied().collect::<Vec<_>>();
        let a = [(0, 1), (1, 1), (2, 2), (8, 8), (16, 2), (18, 1), (24, 8), (32, 1), (40, 16), (56, 1), (64, 8), (72, 8), (80, 4), (84, 1), (88, 8), (96, 8)];
        let l = complete(pk, &[st(&a)]).unwrap();
        assert!(l.contains(&(13, 48, 8)) && l.contains(&(23, 96, 8)) && l.len() == pk.len() + 2, "{n}: {l:?}");
        // a store that no count explains, or nothing new
        assert_eq!(complete(pk, &[st(&[(4, 1), (96, 8)])]), None);
        assert_eq!(complete(&l, &[st(&a)]), None);
    }

    /// Podcasts, on Play. MediaLibrary.Item.init, 48 words: three enums its library may still change go by address, the
    /// ones it says it won't are a byte (a state) and a number with a nil flag (AdamID). Copied as words, the callee read
    /// Bools as pointers.
    #[test]
    fn podcast_episode() {
        let s = signature("$s18PodcastsFoundation0A12MediaLibraryC0C4ItemV5title8assetURL013fallbackAssetH006streamH004feedH011languageTag12storeTrackId012podcastStoreQ04uuid4guid17externalContentID6author8duration8playhead21preferredPlaybackRate22playbackSettingsSource07artworkH015itemDescription13serverArtwork14isSubscribable11releaseDate5album20isSubscriptionActive10isExplicit12isRestricted20subscriptionRequired8itemType9priceType9mediaKind010downloadedC5Kinds08requiresJ5Token0G19TokenExpirationDate13episodeNumber12seasonNumber0R8IsSerial019showArtworkTemplateH011artworkInfo20transcriptIdentifier18isAppleNewsEpisode19isAppleMusicEpisode16transcriptSource05shareH00R4UUID011restorationweX09isShallow14isFromSidepack0L7Deleted0R17SubscriptionState0R11PageContextAESSSg_A27_A27_A27_A27_A27_AA04AdamX0VSgA30_A27_A27_A27_A27_S2dSgSfSgA27_0B00H0VSgA27_AA13ServerArtworkCSgSbA33_4DateVSgA27_S4bAE0E4TypeOSgAA9PriceTypeOSgAA24PodcastEpisodeAttributesC0C4KindOSgShyA52_GSbA42_s5Int64VA56_SbA27_SDySSA33_4DataVGA27_S2bA27_A36_A27_A27_S3bAA17PodcastStateModelV14SanitizedStateOSgA27_tcfC").unwrap();
        let Answer::Packed(l) = from_name(&s) else { panic!() };
        // storeTrackId and its flag; itemType, priceType, mediaKind; the last Bool, the state, the page's context
        for e in [(6, 32, 8), (7, 40, 1), (35, 240, 8), (36, 248, 8), (37, 256, 8)] {
            assert!(l.contains(&e), "{e:?} {l:?}");
        }
        assert_eq!(l[60..64].iter().map(|e| (e.1, e.2)).collect::<Vec<_>>(), [(418, 1), (419, 1), (424, 8), (432, 8)]);
        // what ShelfKit stores before its call
        let at = [(0, 8), (8, 8), (16, 16), (32, 8), (40, 1), (48, 8), (56, 1), (64, 16), (80, 16), (96, 16), (112, 8), (120, 8), (128, 8), (136, 1), (144, 8), (152, 16), (168, 8), (176, 16), (192, 8), (200, 1), (208, 8), (216, 16), (232, 1), (233, 1), (234, 1), (235, 1), (240, 8), (248, 8), (256, 8), (264, 8), (272, 1), (280, 8), (288, 8), (296, 8), (304, 1), (312, 16), (328, 8), (336, 8), (344, 8), (352, 2), (360, 16), (376, 8), (384, 16), (400, 16), (416, 4), (424, 16)];
        assert!(at.iter().all(|&(o, z)| l.iter().filter(|e| e.1 < REG && o <= e.1 && e.1 + e.2 <= o + z).map(|e| e.2).sum::<u16>() == z));
    }

    /// WidgetNowPlayingInfo.init: the metadata leaves open whether a ContentID goes by address or in three pieces; the call says
    /// pieces.
    #[test]
    fn address_or_pieces() {
        let s = signature("$s18PodcastsFoundation20WidgetNowPlayingInfoV16currentEpisodeID02isE018predictedStartDate0k10CompletionM013timeRemaining8duration022showPlayerArtworkUntilM0AcA07ContentI0OSg_Sb0B00M0VSgAQSdSgArQtcfC").unwrap();
        assert!(matches!(from_name(&s), Answer::Open(_)));
        let Answer::Packed(l) = from_calls(&s, &[st(&[(0, 8), (8, 1), (16, 8)])]) else { panic!() };
        assert_eq!(l[..5], [(0, REG + 6, 8), (1, REG + 7, 8), (2, 0, 8), (3, 8, 1), (4, 16, 8)]);
        // nothing seen: the address
        assert_eq!(from_calls(&s, &[st(&[(0, 8)])]), Answer::Plain);
    }

    /// Two calls that say different things settle nothing.
    #[test]
    fn calls_that_disagree() {
        let s = Sig { args: vec![Arg::Unknown("?".into()), Arg::Is((8, false)), Arg::Is((8, false)), Arg::Is((8, false)), Arg::Is((8, false)), Arg::Is((8, false)), Arg::Is((8, false)), Arg::Is((1, false)), Arg::Is((1, false)), Arg::Is((4, false))], tail: 4 };
        let (a, b) = (st(&[(0, 1), (1, 1), (4, 4)]), st(&[(0, 1), (4, 4)]));
        assert!(matches!(from_calls(&s, &[a.clone()]), Answer::Packed(_)));
        assert!(matches!(from_calls(&s, &[b.clone()]), Answer::Packed(_)));
        assert!(matches!(from_calls(&s, &[a, b]), Answer::Open(_)));
    }

    /// GameServices' types are private. AchievementDescription.init (gamed): the caller copies the Int?'s nil byte and the
    /// Bool behind it with one 2-byte store. Profile.init: a word and two Bool?s, no matter how many FP registers the
    /// private types might fill.
    #[test]
    fn game_services() {
        let s = signature("$s12GameServices22AchievementDescriptionV4game2id7groupId5title010unachievedD008achievedD013maximumPoints8isHidden0N10Replayable13rarityPercent5image18activityIdentifier0T10Properties12releaseStateAcA3RefVyAA0A0_pG_S2SSgS3SSiSgS2bSdSgASyAA11ImageEntity_pGSgAVSDyS2SGSgAA07ReleaseX0OSgtcfC").unwrap();
        let mut at = st(&[(0, 8), (8, 8), (16, 8), (24, 8), (32, 2), (34, 1), (40, 8), (48, 1), (56, 8), (64, 8), (72, 8), (80, 8), (88, 8)]);
        let Answer::Packed(l) = from_calls(&s, &[at.clone()]) else { panic!() };
        let want = [(2, 0, 8), (3, 8, 8), (4, 16, 8), (5, 24, 8), (6, 32, 1), (7, 33, 1), (8, 34, 1), (9, 40, 8), (10, 48, 1), (11, 56, 8), (12, 64, 8), (13, 72, 8), (14, 80, 8), (15, 88, 8)];
        assert_eq!(l[..16], [&[(0, REG + 6, 8), (1, REG + 7, 8)], &want[..]].concat());
        // four bytes in one store, and only three of them arguments
        at.stores[4].size = 4;
        at.stores.remove(5);
        assert!(matches!(from_calls(&s, &[at]), Answer::Open(_)));

        let s = signature("$s12GameServices7ProfileV6player13subscriptions7contact8nickname0F4Name5image7artwork15isChallengeable29supportsMultiplayerActivitiesAcA3RefVyAA6Player_pG_AC13SubscriptionsVANyAA7Contact_pGSgSSSgAvNyAA11ImageEntity_pGSgAA7ArtworkVSgSbSgA1_tcfC").unwrap();
        let Answer::Packed(l) = from_calls(&s, &[st(&[(0, 8), (8, 1), (9, 1)])]) else { panic!() };
        assert_eq!(l[..5], [(0, REG + 6, 8), (1, REG + 7, 8), (2, 0, 8), (3, 8, 1), (4, 9, 1)]);
    }

    /// ActivityKit's ActivityRequest.init (mediaremoteagent): ActivityProtectionType isn't in the public interface. Its
    /// metadata says a byte; without that, as here, the name alone makes it an address. Its call stores a byte for it, behind two Bools in one store.
    #[test]
    fn name_refuted_by_the_call() {
        let s = signature("$s11ActivityKit0A0C7RequestV10attributes7content12sceneTargets010alertSceneG019presentationOptions0E14SourceRequests11isEphemeral0N9Unbounded0N9Momentary0N9Important15protectionClass9startDateAEyx_Gx_AA0A7ContentVy0W5StateQzGSDyAA0a12PresentationK0V0aY11DestinationOAA0I6TargetOADOGA3_AYSayAA0awL0OADOGS4bAA0a10ProtectionT0OSg10Foundation0V0VtcfC").unwrap();
        let Answer::Packed(l) = from_name(&s) else { panic!() };
        assert_eq!(l[2..5], [(2, 0, 1), (3, 1, 1), (4, 2, 1)]);
        let mut s = s;
        let i = s.args.iter().rposition(|a| *a == Arg::Is((1, false))).unwrap();
        s.args[i] = Arg::Address("ActivityKit.ActivityProtectionType".into());
        let Answer::Packed(l) = from_name(&s) else { panic!() };
        assert_eq!(l[2..5], [(2, 0, 1), (3, 1, 1), (4, 8, 8)]);
        let call = st(&[(0, 2), (2, 1), (8, 8), (16, 8), (24, 8)]);
        let Answer::Packed(l) = from_calls(&s, &[call]) else { panic!() };
        assert_eq!(l[2..8], [(2, 0, 1), (3, 1, 1), (4, 2, 1), (5, 8, 8), (6, 16, 8), (7, 24, 8)]);
        // stores the name explains, and a word of the caller's own, change nothing
        let by_name = from_name(&s);
        assert_eq!(from_calls(&s, &[st(&[(0, 1), (1, 1), (8, 8), (16, 8), (72, 8)])]), by_name);
    }

    /// FindMyLocate.Device.init(String, String, String, Bool x 5): x6 and x7 hold the first two, one byte each for the rest.
    #[test]
    fn bools_a_byte_each() {
        let l = lay_of("$s12FindMyLocate6DeviceV10identifier10deviceName03idsD2Id8isActive0j4ThisD00J9Companion0J13AutoMeCapable0J19InQuickSwitchCircleACSS_S2SS5btcfC");
        assert_eq!(l[2..5], [(2, 0, 1), (3, 1, 1), (4, 2, 1)]);
    }

    /// The functions whose layout gen_swiftpk.py read from the callees: where the name alone is enough, it says the same.
    #[test]
    fn same_as_the_callees_read() {
        // their callees load several Bools with one instruction, which the generator took for one wide argument
        let merged = ["$s12FindMyLocate6DeviceV", "$s16WeatherAnalytics25LocationViewLoadErrorDataV"];
        let mut known = 0;
        for (n, pk) in crate::swiftpk_db::SWIFT_PK {
            let Some(Answer::Packed(l)) = signature(n).map(|s| from_name(&s)) else { continue };
            known += 1;
            if !merged.iter().any(|m| n.starts_with(m)) {
                assert!(pk.iter().all(|e| l.contains(e)), "{n}: {l:?}, not {pk:?}");
            }
        }
        assert!(known >= 8, "{known}");
    }

    #[test]
    fn types() {
        // M.f(8 x Int, Int?, Bool?, Double?, Int32?, String?, CGPoint?, Date, Int16)
        let l = lay_of("$s1M1fyySi_S7iSiSgSbSgSdSgs5Int32VSgSSSgSo7CGPointVSg10Foundation4DateVs5Int16VtF");
        let want = [(2, 0, 8), (3, 8, 1), (4, 9, 1), (5, 16, 8), (6, 24, 1), (7, 32, 8), (8, 40, 8), (9, 48, 8), (10, 56, 8), (11, 64, 8), (12, 72, 1), (13, 80, 8), (14, 88, 2)];
        assert_eq!(l[2..15], want);
        // nine doubles, a Float and an Int: the two that don't fit come first on both stacks, x6 and x7 don't
        let l = lay_of("$s1M1fyySd_S8dSfSitF");
        assert_eq!(l[..2], [(0, 0, 8), (1, 8, 4)]);
        // everything in registers, or whole words behind them
        assert_eq!(from_name(&signature("$s1M1fyySi_SbtF").unwrap()), Answer::Plain);
        assert_eq!(from_name(&signature("$s1M1fyySi_S8itF").unwrap()), Answer::Plain);
        // async functions take their arguments differently and aren't called by name
        assert_eq!(signature("$s1M1fyySi_S7iSbtYaF"), None);
    }

    #[test]
    fn tables_are_sorted() {
        assert!(db::TYPES.windows(2).all(|w| w[0].0 < w[1].0));
        assert!(db::RESILIENT.windows(2).all(|w| w[0] < w[1]) && db::OBJECT_PROTOCOLS.windows(2).all(|w| w[0] < w[1]));
    }
}
