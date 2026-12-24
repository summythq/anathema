//! Swift extra inhabitants of a reference, in calls from translated code to native Swift functions.
//!
//! Swift stores the "no value" cases of an Optional around a reference (`K??`, `[T]??`, `String??`) as impossible
//! pointer values, the extra inhabitants. Their numbering differs: #k is `k` on arm64 and `k << 1` on x86_64, which keeps
//! the low bit for Objective-C tagged pointers (SwiftShims System.h; IRGen getHeapObjectFixedExtraInhabitantValue). #0 is
//! 0 on both, so `T?` agrees; `T??` does not. Translated code builds such values with the arm rule, native code reads
//! them with the x86 rule and takes `1` for an object (the read at 0x11 in Control Center), and the other way round.
//!
//! For a native Swift function whose parameter and result types are known from its mangled name, this finds the argument
//! and result registers that hold such a reference word; rt/aot_abi.c aot_call_swiftxi converts them around the call
//! (a word below 4 GB is an extra inhabitant, never an object: Darwin keeps the low 4 GB unmapped). Only a small grammar
//! is read: anything it does not know ends the walk, and the registers after an argument of unknown size are left alone,
//! so an unknown name never converts anything.
//!
//! `Data?` is the other case (KNOWN-ISSUES E11): Data is an enum of several references and keeps its tag in their spare
//! bits, 0xF000000000000007 on arm64 and 0xFF00000000000007 on x86_64, so its nil is 0xF000000000000000 in the second word
//! there and 0xFF00000000000000 here. No Data has either value, nor does anything else in practice, so for a function with
//! a `Data?` among its parameters (or results) the runtime looks for them in all registers: that works behind an argument
//! of unknown size too. Freeform's boards need it (Coherence's Capsule.serializedData(_:version:allowedAppFormats:fileSignature:)).

/// Registers to convert: bit k of `args` is arm x(k) before the call, bit k of `res` is x(k) after it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct XiCall {
    pub args: u8,
    pub res: u8,
    /// a `Data?` among the arguments, among the results
    pub data: (bool, bool),
    /// an async function: the results come to its continuation
    pub later: bool,
}

impl XiCall {
    /// The `how` argument of aot_call_swiftxi.
    pub fn how(self) -> u32 {
        self.args as u32 | (self.res as u32) << 8 | (self.data.0 as u32) << 13 | (self.data.1 as u32) << 14 | (self.later as u32) << 15
    }
}

/// The parts of a type a call needs: how many integer registers it takes (None: not known) and which of them hold a
/// reference whose extra inhabitants the type uses (the value word of a class, AnyObject, Array, Dictionary or Set,
/// the second word of a String).
#[derive(Clone, Copy, Debug, PartialEq)]
struct Ty {
    words: Option<u8>,
    slots: u8,
    /// whether it has extra inhabitants at all (an Optional around it then takes no extra tag byte)
    xi: bool,
    /// how many of the slot's extra inhabitants the type's own cases take: from 2 on, #1 is among them, the first one
    /// whose bits differ (a class 0, `K?` 1, `K??` 2)
    used: u8,
    /// Foundation.Data
    data: bool,
}

const UNKNOWN: Ty = Ty { words: None, slots: 0, xi: false, used: 0, data: false };

#[derive(Clone, Debug, PartialEq)]
enum Node {
    Ident(String),
    Module(&'static str),
    /// `y`, the empty list
    Empty,
    /// `_`, after the first element of a list
    Marker,
    Ty(Ty),
    /// a tuple type (a parameter or result list)
    Tuple(Vec<Ty>),
    /// a standard generic type before its arguments: Array, Dictionary, Set (a reference each), a pointer, Optional
    Generic(char),
}

struct P<'a> {
    s: &'a [u8],
    i: usize,
    stack: Vec<Node>,
    subst: Vec<Node>,
    /// the words of the identifiers so far, for `0`
    words: Vec<String>,
}

impl P<'_> {
    fn peek(&self) -> Option<u8> {
        self.s.get(self.i).copied()
    }
    fn next(&mut self) -> Option<u8> {
        let c = self.peek()?;
        self.i += 1;
        Some(c)
    }
    fn natural(&mut self) -> Option<usize> {
        let st = self.i;
        while self.peek().is_some_and(|c| c.is_ascii_digit()) {
            self.i += 1;
        }
        std::str::from_utf8(&self.s[st..self.i]).ok()?.parse().ok()
    }
    /// An identifier, at its first digit; `0` puts words of earlier ones in (the demangler's demangleIdentifier).
    fn identifier(&mut self) -> Option<String> {
        let mut substs = false;
        if self.peek() == Some(b'0') {
            self.i += 1;
            if self.peek() == Some(b'0') {
                return None; // punycode
            }
            substs = true;
        }
        let mut id = String::new();
        loop {
            while substs {
                let Some(c) = self.peek().filter(u8::is_ascii_alphabetic) else { break };
                self.i += 1;
                substs = c.is_ascii_lowercase();
                id += self.words.get((c.to_ascii_lowercase() - b'a') as usize)?;
            }
            if self.peek() == Some(b'0') {
                self.i += 1;
                break;
            }
            let n = self.natural()?;
            let t = std::str::from_utf8(self.s.get(self.i..self.i.checked_add(n)?)?).ok()?;
            self.i += n;
            id += t;
            let b = t.as_bytes();
            let mut start = None;
            for k in 0..=b.len() {
                let c = b.get(k).copied().unwrap_or(0);
                if let Some(st) = start {
                    if c == b'_' || c == 0 || (!b[k - 1].is_ascii_uppercase() && c.is_ascii_uppercase()) {
                        if k - st >= 2 && self.words.len() < 26 {
                            self.words.push(t[st..k].to_string());
                        }
                        start = None;
                    }
                }
                if start.is_none() && !c.is_ascii_digit() && c != b'_' && c != 0 {
                    start = Some(k);
                }
            }
            if !substs {
                break;
            }
        }
        Some(id)
    }
    fn pop_ty(&mut self) -> Option<Ty> {
        match self.stack.pop()? {
            Node::Ty(t) => Some(t),
            _ => None,
        }
    }
    fn push_subst(&mut self, n: Node) {
        self.subst.push(n.clone());
        self.stack.push(n);
    }
    /// `A…`: one or more earlier entities again (the demangler's demangleMultiSubstitutions)
    fn substitution(&mut self) -> Option<()> {
        let mut repeat: Option<usize> = None;
        loop {
            let c = self.next()?;
            let (idx, last) = match c {
                b'a'..=b'z' => ((c - b'a') as usize, false),
                b'A'..=b'Z' => ((c - b'A') as usize, true),
                b'_' => (repeat.take().map_or(0, |n| n + 1) + 26, true),
                b'0'..=b'9' => {
                    self.i -= 1;
                    repeat = Some(self.natural()?);
                    continue;
                }
                _ => return None,
            };
            let n = self.subst.get(idx)?.clone();
            for _ in 0..repeat.take().unwrap_or(1).max(1) {
                self.stack.push(n.clone());
            }
            if last {
                return Some(());
            }
        }
    }
    /// `S…`: a standard type (one letter, maybe a repeat count before it)
    fn standard(&mut self) -> Option<()> {
        let count = if self.peek().is_some_and(|c| c.is_ascii_digit()) { self.natural()? } else { 1 };
        let c = self.next()?;
        if c == b'g' && count == 1 {
            // Optional sugar: the type below, wrapped
            let t = self.pop_ty()?;
            let o = optional(t);
            self.push_subst(Node::Ty(o));
            return Some(());
        }
        let n = match c {
            b'i' | b'u' => Node::Ty(Ty { words: Some(1), slots: 0, xi: false, used: 0, data: false }),
            b'b' => Node::Ty(Ty { words: Some(1), slots: 0, xi: true, used: 0, data: false }),
            b'd' | b'f' => Node::Ty(Ty { words: Some(0), slots: 0, xi: false, used: 0, data: false }),
            b'S' => Node::Ty(Ty { words: Some(2), slots: 0b10, xi: true, used: 0, data: false }),
            b'v' | b'V' | b'O' => Node::Ty(Ty { words: Some(1), slots: 0, xi: true, used: 0, data: false }),
            b'a' | b'D' | b'h' | b'p' | b'P' | b'q' => Node::Generic(c as char),
            b'o' if count == 1 => Node::Module("__C"),
            b'C' if count == 1 => Node::Module("__C_Synthesized"),
            _ => return None,
        };
        for _ in 0..count {
            self.stack.push(n.clone());
        }
        Some(())
    }
    /// `C`, `V`, `O`: a nominal type from its context and name
    fn nominal(&mut self, kind: u8) -> Option<()> {
        let Node::Ident(name) = self.stack.pop()? else { return None };
        let ctx = self.stack.pop()?;
        let ty = match (kind, &ctx) {
            (b'C', _) => Ty { words: Some(1), slots: 1, xi: true, used: 0, data: false },
            (b'V', Node::Module("Swift")) => match name.as_str() {
                "Int8" | "Int16" | "Int32" | "Int64" | "UInt8" | "UInt16" | "UInt32" | "UInt64" => Ty { words: Some(1), slots: 0, xi: false, used: 0, data: false },
                _ => UNKNOWN,
            },
            (b'V', Node::Ident(m)) if m == "CoreGraphics" && name == "CGFloat" => Ty { words: Some(0), slots: 0, xi: false, used: 0, data: false },
            (b'V', Node::Ident(m)) if m == "Foundation" && name == "Data" => Ty { words: Some(2), slots: 0, xi: true, used: 0, data: true },
            _ => UNKNOWN,
        };
        if !matches!(ctx, Node::Ident(_) | Node::Module(_) | Node::Ty(_)) {
            return None;
        }
        self.push_subst(Node::Ty(ty));
        Some(())
    }
    /// `G`: a bound generic type, `base y args… G`
    fn bound_generic(&mut self) -> Option<()> {
        let mut args = vec![];
        loop {
            match self.stack.pop()? {
                Node::Empty => break,
                Node::Ty(t) => args.push(t),
                _ => return None, // `_` between the argument lists of nested generic contexts
            }
        }
        let ty = match self.stack.pop()? {
            Node::Generic('a' | 'D' | 'h') => Ty { words: Some(1), slots: 1, xi: true, used: 0, data: false },
            Node::Generic('p' | 'P') => Ty { words: Some(1), slots: 0, xi: true, used: 0, data: false },
            Node::Generic('q') if args.len() == 1 => optional(args[0]),
            Node::Ty(_) => UNKNOWN,
            _ => return None,
        };
        self.push_subst(Node::Ty(ty));
        Some(())
    }
    /// `t`: a tuple, elements with a `_` after the first one, or `y t` for none
    fn tuple(&mut self) -> Option<()> {
        let mut el = vec![];
        if self.stack.last() == Some(&Node::Empty) {
            self.stack.pop();
        } else {
            loop {
                let first = self.stack.last() == Some(&Node::Marker);
                if first {
                    self.stack.pop();
                }
                el.push(self.pop_ty()?);
                if first {
                    break;
                }
            }
            el.reverse();
        }
        self.stack.push(Node::Tuple(el));
        Some(())
    }
}

fn optional(t: Ty) -> Ty {
    if t.xi {
        Ty { used: t.used.saturating_add(1), ..t }
    } else {
        // no extra inhabitants: a tag byte after the value
        Ty { words: t.words.map(|w| w + 1), slots: t.slots, xi: true, used: 0, data: false }
    }
}

/// A parameter or result list: a tuple's elements, `y` for none, or one type.
fn list(n: Node) -> Option<Vec<Ty>> {
    match n {
        Node::Tuple(v) => Some(v),
        Node::Empty => Some(vec![]),
        Node::Ty(t) => Some(vec![t]),
        _ => None,
    }
}

/// Registers that hold a reference slot, for values laid out from x0 on, up to `limit` registers.
fn mask(tys: &[Ty], limit: u8) -> u8 {
    let mut m = 0u8;
    let mut w = 0u8;
    for t in tys {
        let Some(n) = t.words else { break };
        for b in 0..n {
            if t.slots >> b & 1 != 0 && t.used >= 2 && w + b < limit {
                m |= 1 << (w + b);
            }
        }
        w += n;
        if w >= limit {
            break;
        }
    }
    m
}

fn words(tys: &[Ty]) -> Option<u8> {
    tys.iter().try_fold(0u8, |a, t| Some(a + t.words?))
}

/// M27AOT_NO_SWIFTXI=1 turns both parts off (no conversion around calls, the builtin tables bound as they are), to
/// compare a program with and without them.
pub fn off() -> bool {
    static OFF: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *OFF.get_or_init(|| std::env::var_os("M27AOT_NO_SWIFTXI").is_some_and(|v| v == "1"))
}

/// The registers to convert for a call to native Swift function `name` (a Mach-O symbol, `_$s…`), if any.
pub fn xi_call(name: &str) -> Option<XiCall> {
    let s = name.strip_prefix('_').unwrap_or(name);
    // the runtime gives every generic class libswiftCore's own witness table (rt aot_call_swiftxi, bit 12)
    if matches!(s, "swift_allocateGenericClassMetadata" | "swift_allocateGenericClassMetadataWithLayoutString") {
        return Some(XiCall { args: 0, res: 0x10, data: (false, false), later: false });
    }
    let s = s.strip_prefix("$s")?;
    // the entity's own suffix: a function (maybe throwing), an allocating init, a getter or setter (maybe static).
    // `KF` is tried after `F`: a K before F can be the last letter of a substitution (`AK`).
    let body = s.strip_suffix('Z').unwrap_or(s);
    for (suffix, what) in [("cfC", 'f'), ("KcfC", 'f'), ("F", 'f'), ("KF", 'f'), ("YaF", 'a'), ("YaKF", 'a'), ("vg", 'g'), ("vs", 's')] {
        if let Some(b) = body.strip_suffix(suffix) {
            if let Some(c) = read(b.as_bytes(), what) {
                return (c.args | c.res != 0 || c.data.0 || c.data.1).then_some(c);
            }
        }
    }
    None
}

/// Native functions that hand out the next element of a sequence as an `Element?`, in memory. An element that is itself an
/// Optional of a reference makes that a `T??`, and the end of the sequence is then extra inhabitant 1: a loop in translated
/// code took the native 2 for an object (Podcasts died at the end of an AsyncPublisher of optional objects). Only the call
/// knows the type, so the runtime asks its metadata (rt/aot_swhook.c next_call).
///
/// The number: bit 0 async (the result is there when the continuation runs, and its address was in x0; else in x8), bit 1
/// throwing (async: an error in the continuation's x20), bits 4-6 where the element type comes from, bits 8-10 the argument
/// register that says it.
const NEXT: &[(&str, u32)] = &[
    // AsyncIteratorProtocol.next(), next(isolation:); IteratorProtocol.next(): Self's metadata, then its witness table
    ("$sScI4next7ElementQzSgyYaKFTj", 1 | 2 | N_ASYNC_ITERATOR | 1 << 8),
    ("$sScI4next9isolation7ElementQzSgScA_pSgYi_tYa7FailureQzYKFTj", 1 | 2 | N_ASYNC_ITERATOR | 4 << 8),
    ("$sSt4next7ElementQzSgyFTj", N_ITERATOR),
    // the iterators of AsyncStream, AsyncThrowingStream, the task groups and Observations: Self's metadata, whose first
    // argument is the element
    ("$sScS8IteratorV4nextxSgyYaF", 1 | N_ARGUMENT | 1 << 8),
    ("$sScS8IteratorV4next9isolationxSgScA_pSgYi_tYaF", 1 | N_ARGUMENT | 3 << 8),
    ("$sScs8IteratorV4nextxSgyYaKF", 1 | 2 | N_ARGUMENT | 1 << 8),
    ("$sScs8IteratorV4next9isolationxSgScA_pSgYi_tYaq_YKF", 1 | 2 | N_ARGUMENT | 3 << 8),
    ("$sScG4next9isolationxSgScA_pSgYi_tYaF", 1 | N_ARGUMENT | 3 << 8),
    ("$sScG8IteratorV4next9isolationxSgScA_pSgYi_tYaF", 1 | N_ARGUMENT | 3 << 8),
    ("$sScg4next9isolationxSgScA_pSgYi_tYaKF", 1 | 2 | N_ARGUMENT | 3 << 8),
    ("$sScg8IteratorV4next9isolationxSgScA_pSgYi_tYaq_YKF", 1 | 2 | N_ARGUMENT | 3 << 8),
    ("$s11Observation12ObservationsV8IteratorV4next9isolationxSgScA_pSgYi_tYaq_YKF", 1 | 2 | N_ARGUMENT | 3 << 8),
    // AsyncPublisher.Iterator, AsyncThrowingPublisher.Iterator: the first argument is a Publisher, its Output the element
    ("$s7Combine14AsyncPublisherV8IteratorV4next6OutputQzSgyYaF", 1 | N_PUBLISHER | 1 << 8),
    ("$s7Combine22AsyncThrowingPublisherV8IteratorV4next6OutputQzSgyYaKF", 1 | 2 | N_PUBLISHER | 1 << 8),
    // AnyIterator's box: the class of the object in x20
    ("$ss19_AnyIteratorBoxBaseC4nextxSgyFTj", N_BOX),
];
const N_ASYNC_ITERATOR: u32 = 0;
const N_ITERATOR: u32 = 1 << 4;
const N_ARGUMENT: u32 = 2 << 4;
const N_PUBLISHER: u32 = 3 << 4;
const N_BOX: u32 = 4 << 4;

/// The `how` of rt aot_call_next for a function of NEXT (a Mach-O symbol).
pub fn next_call(name: &str) -> Option<u32> {
    let s = name.strip_prefix('_').unwrap_or(name);
    NEXT.iter().find(|e| e.0 == s).map(|e| e.1)
}

fn read(s: &[u8], what: char) -> Option<XiCall> {
    let mut p = P { s, i: 0, stack: vec![], subst: vec![], words: vec![] };
    while let Some(c) = p.next() {
        match c {
            b'0'..=b'9' => {
                p.i -= 1;
                let id = p.identifier()?;
                p.push_subst(Node::Ident(id));
            }
            b'A' => p.substitution()?,
            b'S' => p.standard()?,
            b's' => p.stack.push(Node::Module("Swift")),
            b'C' | b'V' | b'O' => p.nominal(c)?,
            b'y' => p.stack.push(Node::Empty),
            // the first type parameter of the context
            b'x' => p.stack.push(Node::Ty(UNKNOWN)),
            b'_' => p.stack.push(Node::Marker),
            b'G' => p.bound_generic()?,
            b'E' => {
                // an extension: the type, then the module it is in
                let (Node::Ident(_) | Node::Module(_)) = p.stack.pop()? else { return None };
                p.pop_ty()?;
                p.stack.push(Node::Ty(UNKNOWN));
            }
            b't' => p.tuple()?,
            b'X' if p.peek() == Some(b'l') && p.stack.last() == Some(&Node::Empty) => {
                // `y Xl`: AnyObject, not a substitution of its own
                p.i += 1;
                p.stack.pop();
                p.stack.push(Node::Ty(Ty { words: Some(1), slots: 1, xi: true, used: 0, data: false }));
            }
            // word substitutions (`0`), generics, closures, existentials, async, typed throws ...: not read
            _ => return None,
        }
    }
    let (args, res) = match what {
        'f' | 'a' => {
            let params = list(p.stack.pop()?)?;
            let result = list(p.stack.pop()?)?;
            (params, result)
        }
        'g' => (vec![], list(p.stack.pop()?)?),
        _ => (list(p.stack.pop()?)?, vec![]),
    };
    // more than four result words come back in memory
    let res_mask = if words(&res).is_some_and(|w| w <= 4) { mask(&res, 4) } else { 0 };
    let data = |t: &[Ty]| t.iter().any(|t| t.data && t.used >= 1);
    Some(XiCall { args: mask(&args, 8), res: res_mask, data: (data(&args), data(&res)), later: what == 'a' })
}

#[cfg(test)]
mod tests {
    use super::{xi_call, XiCall};

    fn x(args: u8, res: u8) -> Option<XiCall> {
        Some(XiCall { args, res, data: (false, false), later: false })
    }

    // The names and register layouts are from swiftc 6.4.4's IR for these declarations (both targets agree on the
    // registers; the values in them differ).
    #[test]
    fn repro_library() {
        // nameKK(_: K??) -> String
        assert_eq!(xi_call("_$s2XL6nameKKySSAA1KCSgSgF"), x(0b1, 0));
        // xKKnil() -> K??
        assert_eq!(xi_call("_$s2XL6xKKnilAA1KCSgSgyF"), x(0, 0b1));
        // xB6(_: K) -> P17: an object and an unknown enum
        assert_eq!(xi_call("_$s2XL3xB6yAA3P17OAA1KCF"), None);
        // name(_: S2?) -> String: S2 is not known (spare bits, not this rule)
        assert_eq!(xi_call("_$s2XL4nameySSAA2S2OSgF"), None);
        // generic: not read
        assert_eq!(xi_call("_$s2XL5isNilySSxSglF"), None);
        // K.init(_: Int) -> K
        assert_eq!(xi_call("_$s2XL1KCyACSicfC"), None);
    }

    #[test]
    fn substitutions_and_lists() {
        // f2(x: Int, y: K??) -> K??: AH is K??
        assert_eq!(xi_call("_$s1T2f21x1yAA1KCSgSgSi_AHtF"), x(0b10, 0b1));
        // f3(Int, K??, [Int]??, AnyObject??) -> (K??, Int)
        assert_eq!(xi_call("_$s1T2f3yAA1KCSgSg_SitSi_AFSaySiGSgSgyXlSgSgtF"), x(0b1110, 0b1));
        // f4(String??, W, K??) -> String??: W's size is unknown, so K?? (after it) is left alone
        assert_eq!(xi_call("_$s1T2f4ySSSgSgAD_AA1WVAA1KCSgSgtF"), x(0b10, 0b10));
        // f5(Double, K???) -> Bool: the Double is in d0
        assert_eq!(xi_call("_$s1T2f5ySbSd_AA1KCSgSgSgtF"), x(0b1, 0));
        // K.m(_: K??) -> K??: AC is K, AF K??
        assert_eq!(xi_call("_$s1T1KC1myACSgSgAFF"), x(0b1, 0b1));
        // g1(AnyObject??, AnyObject??) -> Int: AD is AnyObject?? (AnyObject itself is no substitution)
        assert_eq!(xi_call("_$s1T2g1ySiyXlSgSg_ADtF"), x(0b11, 0));
        // g2([K]??, [K]??, [String: Int]??, Set<Int>??)
        assert_eq!(xi_call("_$s1T2g2ySiSayAA1KCGSgSg_AGSDySSSiGSgSgShySiGSgSgtF"), x(0b1111, 0));
        // g3(NSObject??, NSObject??, NSString??)
        assert_eq!(xi_call("_$s1T2g3ySiSo8NSObjectCSgSg_AFSo8NSStringCSgSgtF"), x(0b111, 0));
        // g4(Int?, K??): Int? takes two registers (value, tag)
        assert_eq!(xi_call("_$s1T2g4yS2iSg_AA1KCSgSgtF"), x(0b100, 0));
        // g5(Bool, Int8, Int32, UInt, K??, String, K??): AJ is K??
        assert_eq!(xi_call("_$s1T2g5ySiSb_s4Int8Vs5Int32VSuAA1KCSgSgSSAJtF"), x(0b1001_0000, 0));
        // g6(Error??, Any.Type??): existentials are not read
        assert_eq!(xi_call("_$s1T2g6ySis5Error_pSgSg_ypXpSgSgtF"), None);
        // g7(Data, K??): Data takes two registers
        assert_eq!(xi_call("_$s1T2g7ySi10Foundation4DataV_AA1KCSgSgtF"), x(0b100, 0));
        // n1() -> String??, n4() -> K???
        assert_eq!(xi_call("_$s1T2n1SSSgSgyF"), x(0, 0b10));
        assert_eq!(xi_call("_$s1T2n4AA1KCSgSgSgyF"), x(0, 0b1));
    }

    #[test]
    fn optional_data() {
        let d = |args, res| Some(XiCall { args: 0, res: 0, data: (args, res), later: false });
        // Capsule.serializedData(_: CRContext, version: CRCodableVersion, allowedAppFormats: [Int16]?, fileSignature: Data?)
        // throws -> Data: `0D0` is the word Data, AJ is Data?, and nobody knows the size of a CRCodableVersion
        let n = "_$s9Coherence7CapsuleV14serializedData_7version17allowedAppFormats13fileSignature10Foundation0D0VAA9CRContextC_AA16CRCodableVersionOSays5Int16VGSgAJSgtKF";
        assert_eq!(xi_call(n), d(true, false));
        // Capsule.init(serializedData: Data, allowedAppFormats: [Int16]?, fileSignature: Data?) throws
        assert_eq!(xi_call("_$s9Coherence7CapsuleV14serializedData17allowedAppFormats13fileSignatureACyxG10Foundation0D0V_Says5Int16VGSgAJSgtKcfC"), d(true, false));
        // URLRequest.httpBody, both ways
        assert_eq!(xi_call("_$s10Foundation10URLRequestV8httpBodyAA4DataVSgvs"), d(true, false));
        assert_eq!(xi_call("_$s10Foundation10URLRequestV8httpBodyAA4DataVSgvg"), d(false, true));
        // String.data(using: String.Encoding, allowLossyConversion: Bool) -> Data?
        assert_eq!(xi_call("_$sSS10FoundationE4data5using20allowLossyConversionAA4DataVSgSSAAE8EncodingV_SbtF"), d(false, true));
        // NSFileHandle.read(upToCount: Int) throws -> Data?; and a Data that is always there
        assert_eq!(xi_call("_$sSo12NSFileHandleC10FoundationE4read9upToCountAC4DataVSgSi_tKF"), d(false, true));
        assert_eq!(xi_call("_$s1T1fyy10Foundation4DataVF"), None);
        // f(_: Data?) async throws -> Data?
        assert_eq!(xi_call("_$s1T1fy10Foundation4DataVSgAFYaKF"), Some(XiCall { args: 0, res: 0, data: (true, true), later: true }));
    }

    #[test]
    fn not_swift_functions() {
        assert_eq!(xi_call("_objc_msgSend"), None);
        assert_eq!(xi_call("_$s2XL1KCMa"), None);
        assert_eq!(xi_call("_$s1T1KC1vSivg"), None);
        // f1(_: K) -> (), K? -> K?: an object and #0 are the same on both
        assert_eq!(xi_call("_$s1T2f1yyAA1KCF"), None);
        assert_eq!(xi_call("_$s1T2f1yAA1KCSgADF"), None);
        // throwing, and a K before the F that is a substitution's letter (AK)
        assert_eq!(xi_call("_$s1T2f8yAA1KCSgSgAFKF"), x(0b1, 0b1));
    }

    // bridge::classify looks a function up in the packed stack table first, and that bridge converts no references
    #[test]
    fn no_function_needs_both_rules() {
        let both: Vec<&str> = crate::swiftpk_db::SWIFT_PK.iter().map(|e| e.0).filter(|n| xi_call(&format!("_{n}")).is_some()).collect();
        assert!(both.is_empty(), "packed stack arguments and nested optionals of references: {both:#?}");
    }
}

#[cfg(test)]
mod vwt_tests {
    // link.rs binds the builtin tables to these runtime definitions, by name
    #[test]
    fn arm_rule_tables_are_defined() {
        let rt = include_str!("../rt/aot_abi.c");
        for (native, ours) in crate::link::ARM_RULE_VWT {
            let ours = ours.strip_prefix('_').unwrap();
            let k = match native { "_$sBoWV" => "XI_BO", "_$sBOWV" => "XI_BUNK", _ => "XI_BB" };
            assert!(rt.contains(&format!("const swift_vwt {ours} = XI_VWT({k});")), "{ours}");
            assert!(rt.contains(&format!("\"{}\"", native.strip_prefix('_').unwrap())), "{native}");
        }
    }
}
