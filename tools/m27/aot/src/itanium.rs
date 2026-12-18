//! The little of the Itanium C++ name mangling the bridges need: is this symbol a constructor or destructor, and which
//! of its arguments are `std::string`s?

/// True for a complete or base object constructor or destructor (`C1` `C2` `D1` `D2`, not the deleting `D0`).
/// Apple's arm64 ABI makes these return `this` in x0 and the compiler relies on it: after a constructor it passes x0
/// on as the object. The x86_64 ones return nothing, so the caller would go on with whatever rax held.
pub fn returns_this(name: &str) -> bool {
    let n = name.trim_start_matches('_');
    let Some(s) = n.strip_prefix("ZN").filter(|_| name.len() - n.len() <= 2) else { return false };
    let mut p = P { s: s.as_bytes(), i: 0 };
    p.ctor_dtor().unwrap_or(false)
}

struct P<'a> {
    s: &'a [u8],
    i: usize,
}

/// every step returns None at the end of the string: a name this does not understand is no constructor
impl P<'_> {
    fn at(&self, k: usize) -> Option<u8> {
        self.s.get(self.i + k).copied()
    }
    fn number(&mut self) -> Option<usize> {
        let a = self.i;
        while self.at(0)?.is_ascii_digit() {
            self.i += 1;
        }
        std::str::from_utf8(&self.s[a..self.i]).ok()?.parse().ok()
    }
    fn source_name(&mut self) -> Option<()> {
        let n = self.number()?;
        self.i += n;
        (self.i <= self.s.len()).then_some(())
    }
    /// `<seq-id>_` as in S1_ and T0_
    fn seq(&mut self) -> Option<()> {
        while self.at(0)? != b'_' {
            self.i += 1;
        }
        self.i += 1;
        Some(())
    }
    fn substitution(&mut self) -> Option<()> {
        let c = self.at(1)?;
        self.i += 1;
        if c.is_ascii_lowercase() {
            self.i += 1;
            return Some(());
        }
        self.seq()
    }
    /// the rest of a nested name: the last component before its `E` decides
    fn ctor_dtor(&mut self) -> Option<bool> {
        loop {
            match self.at(0)? {
                b'0'..=b'9' => self.source_name()?,
                b'S' => self.substitution()?,
                b'T' => self.seq()?,
                b'B' | b'L' => self.i += 1,
                b'I' => {
                    self.i += 1;
                    self.list()?
                }
                b'C' | b'D' => {
                    let k = self.at(1)?;
                    self.i += 2;
                    while self.at(0)? == b'B' {
                        self.i += 1;
                        self.source_name()?;
                    }
                    if self.at(0)? == b'I' {
                        self.i += 1;
                        self.list()?; // a constructor template
                    }
                    return Some(matches!(k, b'1' | b'2') && self.at(0)? == b'E');
                }
                _ => return Some(false),
            }
        }
    }
    /// types, names and literals up to and with the closing `E`
    fn list(&mut self) -> Option<()> {
        loop {
            match self.at(0)? {
                b'E' => {
                    self.i += 1;
                    return Some(());
                }
                _ => self.item()?,
            }
        }
    }
    fn item(&mut self) -> Option<()> {
        match self.at(0)? {
            b'0'..=b'9' => self.source_name()?,
            b'S' => self.substitution()?,
            b'T' => self.seq()?,
            b'I' | b'J' | b'N' | b'F' | b'X' | b'Z' => {
                self.i += 1;
                self.list()?
            }
            b'L' => {
                self.i += 1;
                if self.at(0)? == b'_' {
                    self.i += 2; // the address of a function or variable: L_Z<encoding>E
                    return self.list();
                }
                self.item()?; // its type, then the value
                while self.at(0)? != b'E' {
                    self.i += 1;
                }
                self.i += 1
            }
            b'A' => {
                self.i += 1;
                self.seq()?
            }
            b'D' => {
                let k = self.at(1)?;
                self.i += 2;
                match k {
                    b't' | b'T' => self.list()?,
                    b'v' => self.seq()?,
                    _ => {}
                }
            }
            b'U' if self.at(1)? == b'l' => {
                self.i += 2;
                self.list()?;
                self.seq()?
            }
            b'U' if self.at(1)? == b't' => {
                self.i += 2;
                self.seq()?
            }
            _ => self.i += 1,
        }
        Some(())
    }
}

/// How a `std::string` argument is passed: all three by address (a string by value is a temporary of the caller's).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum StrArg {
    /// `const std::string &`: the callee only reads it
    ConstRef,
    /// `std::string &` or `&&`: the callee may change it or take its buffer
    Ref,
    /// `std::string`: the callee owns the temporary for the call and may move out of it; the caller destroys it
    ByValue,
}

/// The `std::string` arguments of a C++ function and whether it returns a `const std::string &`, by argument
/// register (x0..x7, `this` counted).
#[derive(Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct StrSig {
    pub args: Vec<(u8, StrArg)>,
    pub ret_ref: bool,
    /// `this` is only assumed: the name is under a class but neither qualified nor a constructor, so it may be a
    /// static member (UsdStage::Open, os_workgroup_managed::make), whose arguments start at x0. The bridge looks at
    /// the registers to decide (aot_xstr_static).
    pub maybe_static: bool,
}

/// libc++'s `std::string` (the inline namespace `__1`), as `D` spells a type.
const STD_STRING: &str = "std::__1::basic_string<c,std::__1::char_traits<c>,std::__1::allocator<c>>";

/// Classes with a non-trivial destructor that every ABI passes by address: one register, like a pointer.
const BY_ADDRESS: &[&str] = &["std::__1::shared_ptr<", "std::__1::weak_ptr<", "std::__1::unique_ptr<", "std::__1::function<", "std::__1::vector<", "std::__1::basic_string<"];

/// What a parsed type means for the argument registers.
#[derive(Clone, Debug, PartialEq)]
enum Ty {
    Void,
    /// one general register (integers, pointers, references, enums are unknown: see Class)
    Gpr,
    /// a floating-point register
    Fp,
    Str,
    ConstStr,
    RefStr,
    RefConstStr,
    /// a class or enum by value: how it travels depends on its size and copy constructor, which the name does not say
    Class(String),
    /// a function type (as an argument it is a pointer)
    Func,
    /// anything else: no register can be told after it
    Bad,
}

fn class_ty(key: &str) -> Ty {
    if key == STD_STRING {
        Ty::Str
    } else {
        Ty::Class(key.to_string())
    }
}

/// A C++ function's name read as far as the string arguments need: the substitution table (Itanium ABI 5.1.10, in
/// the order LLVM's demangler builds it) is kept exactly, because `S5_` may be the string.
struct D<'a> {
    s: &'a [u8],
    i: usize,
    subs: Vec<(String, Ty)>,
    /// the template arguments of the function itself (`T_`)
    targs: Vec<(String, Ty)>,
}

/// The function's name: its class or namespace, whether `this` is certain (cv- or ref-qualified, a constructor or
/// destructor) and whether it is a template (whose return type is mangled first).
struct Name {
    key: String,
    prefix: Option<String>,
    member: bool,
    ctor_dtor: bool,
    template: bool,
}

impl D<'_> {
    fn at(&self, k: usize) -> Option<u8> {
        self.s.get(self.i + k).copied()
    }
    fn eat(&mut self, c: u8) -> bool {
        let y = self.at(0) == Some(c);
        self.i += y as usize;
        y
    }
    fn number(&mut self) -> Option<usize> {
        let a = self.i;
        while self.at(0)?.is_ascii_digit() {
            self.i += 1;
        }
        std::str::from_utf8(&self.s[a..self.i]).ok()?.parse().ok()
    }
    fn source_name(&mut self) -> Option<String> {
        let n = self.number()?;
        let b = self.s.get(self.i..self.i + n)?;
        self.i += n;
        Some(String::from_utf8_lossy(b).into_owned())
    }
    fn abi_tags(&mut self, key: &mut String) -> Option<()> {
        while self.eat(b'B') {
            let t = self.source_name()?;
            key.push_str(&format!("[abi:{t}]"));
        }
        Some(())
    }
    /// a source name or an operator, with its ABI tags
    fn unqualified(&mut self) -> Option<String> {
        let c = self.at(0)?;
        let mut k = if c.is_ascii_digit() {
            self.source_name()?
        } else if c.is_ascii_lowercase() && self.at(1)?.is_ascii_alphabetic() {
            let op = std::str::from_utf8(&self.s[self.i..self.i + 2]).ok()?.to_string();
            // conversion and literal operators carry a type or a name
            if op == "cv" || op == "li" || op == "dt" {
                return None;
            }
            self.i += 2;
            format!("operator{op}")
        } else {
            return None;
        };
        self.abi_tags(&mut k)?;
        Some(k)
    }
    /// `S_`, `S<seq-id>_` or a `std::` abbreviation
    fn substitution(&mut self) -> Option<(String, Ty)> {
        self.i += 1;
        let c = self.at(0)?;
        let abbr = |k: &str| Some((k.to_string(), Ty::Class(k.to_string())));
        match c {
            b'a' | b'b' | b's' | b'i' | b'o' | b'd' => {
                self.i += 1;
                abbr(match c {
                    b'a' => "std::allocator",
                    b'b' => "std::basic_string",
                    b's' => "std::string",
                    b'i' => "std::istream",
                    b'o' => "std::ostream",
                    _ => "std::iostream",
                })
            }
            b'_' => {
                self.i += 1;
                self.subs.first().cloned()
            }
            _ => {
                let mut n = 0usize;
                loop {
                    let d = self.at(0)?;
                    self.i += 1;
                    match d {
                        b'0'..=b'9' => n = n * 36 + (d - b'0') as usize,
                        b'A'..=b'Z' => n = n * 36 + (d - b'A') as usize + 10,
                        b'_' => break,
                        _ => return None,
                    }
                }
                self.subs.get(n + 1).cloned()
            }
        }
    }
    fn template_args(&mut self) -> Option<Vec<(String, Ty)>> {
        self.i += 1; // I
        let mut v = vec![];
        while !self.eat(b'E') {
            match self.at(0)? {
                b'L' => {
                    let a = self.i;
                    self.i += 1;
                    if self.at(0)? == b'_' {
                        return None; // the address of an entity
                    }
                    if self.at(0)?.is_ascii_lowercase() {
                        self.i += 1;
                    } else {
                        self.ty()?;
                    }
                    while self.at(0)? != b'E' {
                        self.i += 1;
                    }
                    self.i += 1;
                    v.push((String::from_utf8_lossy(&self.s[a..self.i]).into_owned(), Ty::Bad));
                }
                b'J' => {
                    // a pack: its elements, as one argument
                    let mut k = String::from("J");
                    self.i += 1;
                    while !self.eat(b'E') {
                        k.push_str(&self.ty()?.0);
                        k.push(',');
                    }
                    v.push((k, Ty::Bad));
                }
                b'X' => return None,
                _ => v.push(self.ty()?),
            }
        }
        Some(v)
    }
    fn args_key(a: &[(String, Ty)]) -> String {
        format!("<{}>", a.iter().map(|x| x.0.as_str()).collect::<Vec<_>>().join(","))
    }
    /// `N [cv] [ref] <prefix> <unqualified> E`
    fn nested(&mut self, function: bool) -> Option<Name> {
        self.i += 1; // N
        let mut member = false;
        while matches!(self.at(0)?, b'r' | b'V' | b'K' | b'R' | b'O') {
            member = true;
            self.i += 1;
        }
        let mut so_far: Option<String> = None;
        let mut prefix: Option<String> = None;
        let (mut ctor_dtor, mut template, mut pushed) = (false, false, false);
        if self.at(0)? == b'S' && self.at(1)? == b't' {
            self.i += 2;
            so_far = Some("std".into());
        }
        let join = |a: &Option<String>, b: &str| match a {
            Some(a) => format!("{a}::{b}"),
            None => b.to_string(),
        };
        loop {
            if self.eat(b'E') {
                break;
            }
            self.eat(b'L');
            if self.eat(b'M') {
                continue;
            }
            match self.at(0)? {
                b'I' => {
                    let a = self.template_args()?;
                    let k = format!("{}{}", so_far.as_ref()?, Self::args_key(&a));
                    if function {
                        self.targs = a;
                    }
                    self.subs.push((k.clone(), class_ty(&k)));
                    so_far = Some(k);
                    template = true;
                    pushed = true;
                    continue;
                }
                b'T' => return None,
                b'D' if matches!(self.at(1)?, b't' | b'T') => return None,
                b'S' if self.at(1)? != b't' => {
                    let (k, _) = self.substitution()?;
                    if so_far.is_some() {
                        let k = join(&so_far, &k);
                        self.subs.push((k.clone(), class_ty(&k)));
                        pushed = true;
                        so_far = Some(k);
                    } else {
                        so_far = Some(k);
                    }
                    continue;
                }
                b'C' | b'D' => {
                    let k = self.at(1)?;
                    if !(matches!(self.at(0)?, b'C') && matches!(k, b'1' | b'2' | b'3') || matches!(self.at(0)?, b'D') && matches!(k, b'0' | b'1' | b'2')) {
                        return None;
                    }
                    let class = so_far.clone()?;
                    self.i += 2;
                    let mut n = format!("{}{class}", if self.s[self.i - 2] == b'D' { "~" } else { "" });
                    self.abi_tags(&mut n)?;
                    prefix = Some(class);
                    so_far = Some(join(&so_far, &n));
                    ctor_dtor = true;
                    member = true;
                }
                _ => {
                    let n = self.unqualified()?;
                    prefix = so_far.clone();
                    so_far = Some(join(&so_far, &n));
                    ctor_dtor = false;
                }
            }
            template = false;
            self.subs.push((so_far.clone()?, class_ty(so_far.as_ref()?)));
            pushed = true;
        }
        if !pushed {
            return None;
        }
        self.subs.pop(); // the whole name is no substitution candidate
        Some(Name { key: so_far?, prefix, member, ctor_dtor, template })
    }
    /// `[St] <unqualified> [<template-args>]` outside a nested name
    fn unscoped(&mut self, function: bool) -> Option<Name> {
        let mut key = if self.at(0)? == b'S' && self.at(1)? == b't' {
            self.i += 2;
            format!("std::{}", self.unqualified()?)
        } else {
            self.unqualified()?
        };
        let mut template = false;
        if self.at(0) == Some(b'I') {
            self.subs.push((key.clone(), class_ty(&key))); // an unscoped template name is substitutable
            let a = self.template_args()?;
            key.push_str(&Self::args_key(&a));
            if function {
                self.targs = a;
            }
            template = true;
        }
        Some(Name { key, prefix: None, member: false, ctor_dtor: false, template })
    }
    /// a type, pushed as a substitution candidate where the ABI says so
    fn ty(&mut self) -> Option<(String, Ty)> {
        let c = self.at(0)?;
        let builtin = |t: Ty| Some((format!("{}", c as char), t));
        let r: (String, Ty) = match c {
            b'v' => {
                self.i += 1;
                return builtin(Ty::Void);
            }
            b'w' | b'b' | b'c' | b'a' | b'h' | b's' | b't' | b'i' | b'j' | b'l' | b'm' | b'x' | b'y' => {
                self.i += 1;
                return builtin(Ty::Gpr);
            }
            b'f' | b'd' => {
                self.i += 1;
                return builtin(Ty::Fp);
            }
            b'n' | b'o' | b'e' | b'g' | b'z' => {
                self.i += 1;
                return builtin(Ty::Bad);
            }
            b'D' => match self.at(1)? {
                b'n' | b'i' | b's' | b'u' => {
                    self.i += 2;
                    return Some((format!("D{}", self.s[self.i - 1] as char), Ty::Gpr));
                }
                b'f' | b'd' | b'e' | b'h' => {
                    self.i += 2;
                    return Some(("Df".into(), Ty::Bad));
                }
                b'p' => {
                    self.i += 2;
                    let (k, _) = self.ty()?;
                    (format!("Dp{k}"), Ty::Bad)
                }
                _ => return None,
            },
            b'r' | b'V' | b'K' => {
                let mut q = String::new();
                while matches!(self.at(0)?, b'r' | b'V' | b'K') {
                    q.push(self.at(0)? as char);
                    self.i += 1;
                }
                if matches!(self.at(0)?, b'F' | b'D') {
                    return None; // a cv-qualified function type
                }
                let (k, t) = self.ty()?;
                let t = match t {
                    Ty::Str if q.contains('K') => Ty::ConstStr,
                    t => t,
                };
                (format!("{q}{k}"), t)
            }
            b'U' => {
                self.i += 1;
                let q = self.source_name()?;
                if !q.starts_with("objcproto") && self.at(0)? == b'I' {
                    self.template_args()?;
                }
                let (k, t) = self.qualified()?;
                let t = if q == "block_pointer" { Ty::Gpr } else { t };
                (format!("U{q}{k}"), t)
            }
            b'F' => {
                self.i += 1;
                self.eat(b'Y');
                let mut k = String::from("F");
                loop {
                    if self.eat(b'E') {
                        break;
                    }
                    if matches!(self.at(0)?, b'R' | b'O') && self.at(1)? == b'E' {
                        self.i += 2;
                        break;
                    }
                    k.push_str(&self.ty()?.0);
                    k.push(',');
                }
                (k, Ty::Func)
            }
            b'M' => {
                self.i += 1;
                let (a, _) = self.ty()?;
                let (b, t) = self.ty()?;
                (format!("M{a}{b}"), if t == Ty::Func { Ty::Bad } else { Ty::Gpr })
            }
            b'T' => {
                self.i += 1;
                let n = if self.eat(b'_') {
                    0
                } else {
                    let n = self.number()? + 1;
                    if !self.eat(b'_') {
                        return None;
                    }
                    n
                };
                if self.at(0) == Some(b'I') {
                    return None;
                }
                self.targs.get(n).cloned().unwrap_or(("T".into(), Ty::Bad))
            }
            b'P' => {
                self.i += 1;
                let (k, _) = self.ty()?;
                (format!("P{k}"), Ty::Gpr)
            }
            b'R' | b'O' => {
                self.i += 1;
                let (k, t) = self.ty()?;
                let t = match t {
                    Ty::ConstStr if c == b'R' => Ty::RefConstStr,
                    Ty::Str | Ty::ConstStr => Ty::RefStr,
                    _ => Ty::Gpr,
                };
                (format!("{}{k}", c as char), t)
            }
            b'S' if self.at(1)? != b't' => {
                let (k, t) = self.substitution()?;
                if self.at(0) != Some(b'I') {
                    return Some((k, t)); // a substitution is not a candidate again
                }
                let a = self.template_args()?;
                let k = format!("{k}{}", Self::args_key(&a));
                (k.clone(), class_ty(&k))
            }
            b'N' => {
                let n = self.nested(false)?;
                (n.key.clone(), class_ty(&n.key))
            }
            b'0'..=b'9' | b'S' => {
                let n = self.unscoped(false)?;
                (n.key.clone(), class_ty(&n.key))
            }
            _ => return None,
        };
        self.subs.push(r.clone());
        Some(r)
    }
    /// what follows a vendor qualifier: cv-qualifiers and a type, one candidate with the qualifier
    fn qualified(&mut self) -> Option<(String, Ty)> {
        if self.at(0)? == b'U' {
            self.i += 1;
            let q = self.source_name()?;
            let (k, t) = self.qualified()?;
            return Some((format!("U{q}{k}"), t));
        }
        let mut q = String::new();
        while matches!(self.at(0)?, b'r' | b'V' | b'K') {
            q.push(self.at(0)? as char);
            self.i += 1;
        }
        let (k, t) = self.ty()?;
        let t = match t {
            Ty::Str if q.contains('K') => Ty::ConstStr,
            t => t,
        };
        Some((format!("{q}{k}"), t))
    }
}

/// The function's name and its parameter types; None for a name this does not read to its end.
fn function(name: &str) -> Option<(Name, Option<Ty>, Vec<Ty>)> {
    let n = name.strip_prefix("__Z").or_else(|| name.strip_prefix("_Z"))?;
    let mut d = D { s: n.as_bytes(), i: 0, subs: vec![], targs: vec![] };
    let f = match d.at(0)? {
        b'N' => d.nested(true)?,
        b'0'..=b'9' => d.unscoped(true)?,
        b'S' if d.at(1)? == b't' => d.unscoped(true)?,
        _ => return None,
    };
    let ret = if f.template && !f.ctor_dtor { Some(d.ty()?.1) } else { None };
    let mut params = vec![];
    while d.i < d.s.len() {
        params.push(d.ty()?.1);
    }
    if params == [Ty::Void] {
        params.clear();
    }
    (!params.is_empty() || d.i == d.s.len()).then_some((f, ret, params))
}

/// The class a C++ import shows to be one: the class of a constructor, destructor or cv/ref-qualified member, or of a
/// vtable, typeinfo or typeinfo name. Used to tell members (with `this` in x0) from namespace functions, which the
/// mangling spells alike.
pub fn class_of(name: &str) -> Option<String> {
    let n = name.strip_prefix("__Z").or_else(|| name.strip_prefix("_Z"))?;
    if let Some(t) = n.strip_prefix("TV").or_else(|| n.strip_prefix("TI")).or_else(|| n.strip_prefix("TS")) {
        let mut d = D { s: t.as_bytes(), i: 0, subs: vec![], targs: vec![] };
        let (k, _) = d.ty()?;
        return (d.i == d.s.len()).then_some(k);
    }
    let (f, _, _) = function(name)?;
    if f.member {
        return f.prefix;
    }
    None
}

/// The `std::string` arguments of C++ import `name` (and whether it returns a `const std::string &`), when the name
/// says where each one is. `is_class` tells whether a prefix is a class (then a function under it has `this` in
/// x0); a function whose prefix may be a namespace gets None. libc++'s own functions are rt/aot_cxx.cpp's business.
pub fn string_args(name: &str, is_class: &dyn Fn(&str) -> bool) -> Option<StrSig> {
    let (f, ret, params) = function(name)?;
    if f.key.starts_with("std::") {
        return None;
    }
    let ret_ref = ret == Some(Ty::RefConstStr);
    let last = params.iter().rposition(|t| matches!(t, Ty::Str | Ty::ConstStr | Ty::RefStr | Ty::RefConstStr));
    if last.is_none() && !ret_ref {
        return None;
    }
    let this = f.member || f.prefix.as_deref().is_some_and(is_class);
    if f.prefix.is_some() && !this {
        return None;
    }
    let mut reg = this as u8;
    let mut args = vec![];
    for t in &params[..last.map_or(0, |l| l + 1)] {
        let k = match t {
            Ty::Gpr | Ty::Func => None,
            Ty::Fp => continue,
            Ty::Str | Ty::ConstStr => Some(StrArg::ByValue),
            Ty::RefStr => Some(StrArg::Ref),
            Ty::RefConstStr => Some(StrArg::ConstRef),
            Ty::Class(k) if BY_ADDRESS.iter().any(|p| k.starts_with(p)) => None,
            Ty::Class(_) | Ty::Void | Ty::Bad => return None,
        };
        if let Some(k) = k {
            args.push((reg, k));
        }
        reg += 1;
    }
    if args.iter().any(|a| a.0 >= 8) {
        return None;
    }
    Some(StrSig { args, ret_ref, maybe_static: !f.member && f.prefix.is_some() })
}

#[cfg(test)]
mod tests {
    use super::returns_this;

    #[test]
    fn tells_constructors_and_destructors_from_the_rest() {
        for n in [
            "__ZNSt3__16localeC1Ev",
            "__ZNSt3__16localeC1ERKS0_",
            "__ZNSt3__16localeD1Ev",
            "__ZNSt3__119__shared_weak_countD2Ev",
            "__ZNSt3__112basic_stringIcNS_11char_traitsIcEENS_9allocatorIcEEEC1ERKS5_",
            "__ZNSt3__112basic_stringIcNS_11char_traitsIcEENS_9allocatorIcEEEC1B9nqe220106ILi0EEEPKc",
            "__ZN3FooILm24EN3Bar1XILb1EEELNS_1EE3EA4_cEC2Ei",
            "__ZN1AI3$_0UlvE_EC1ERKS1_",
            "__ZN3WTF8FunctionIFvvEED1Ev",
            "__ZN1AIXadL_ZN1B1fEvEEEC1Ev",
        ] {
            assert!(returns_this(n), "{n}");
        }
        assert!(matches!(crate::bridge::classify("__ZNSt3__16localeC1Ev"), crate::bridge::Kind::ReturnsThis));
        for n in [
            "__ZNSt3__16localeaSERKS0_",
            "__ZNKSt3__16locale4nameEv",
            "__ZNKSt3__16locale9use_facetERNS0_2idE",
            "__ZN3FooD0Ev",
            "__ZN3FoonwEm",
            "__ZN2C12C2E1xEv",
            "__ZNSt3__15ctypeIcE2idE",
            "__ZTVN3FooE",
            "__ZZN3FooC1EvE1x",
            "_$s3Foo3ZNCyACSicfC",
            "_ZN3C1Ev",
            "_free",
            "",
        ] {
            assert!(!returns_this(n), "{n}");
        }
    }
}

#[cfg(test)]
mod string_tests {
    use super::{class_of, string_args, StrArg::*, StrSig};

    // clang's own manglings (arm64-apple-macos, libc++'s std::__1), so the substitution numbers are real
    const S: &str = "NSt3__112basic_stringIcNS0_11char_traitsIcEENS0_9allocatorIcEEEE";

    fn sig(name: &str) -> Option<StrSig> {
        string_args(name, &|p| p == "Foo" || p == "SaClient" || p == "CLConnectionClient" || p == "CLConnectionMessage")
    }
    /// a member whose `this` only the class says (it may be static)
    fn args(v: &[(u8, super::StrArg)]) -> Option<StrSig> {
        Some(StrSig { args: v.to_vec(), ret_ref: false, maybe_static: true })
    }
    /// `this` certain (a constructor, a const member) or none (a free function)
    fn certain(v: &[(u8, super::StrArg)]) -> Option<StrSig> {
        Some(StrSig { args: v.to_vec(), ret_ref: false, maybe_static: false })
    }

    #[test]
    fn finds_the_string_arguments() {
        assert_eq!(sig(&format!("__ZN3Foo3twoERK{S}S8_")), args(&[(1, ConstRef), (2, ConstRef)]));
        assert_eq!(sig(&format!("__ZN3FooC1ERK{S}S6_")), certain(&[(1, ConstRef), (2, ByValue)]));
        assert_eq!(sig(&format!("__ZN3Foo2rvEO{S}")), args(&[(1, Ref)]));
        assert_eq!(sig("__ZN3Foo5mixedEdiNSt3__110shared_ptrIS_EERNS0_12basic_stringIcNS0_11char_traitsIcEENS0_9allocatorIcEEEE"), args(&[(3, Ref)]));
        assert_eq!(sig(&format!("__ZN3Foo5afterERK{S}N2ns3BazE")), args(&[(1, ConstRef)]));
        assert_eq!(sig(&format!("__ZN3Foo4manyEiiiiiiRK{S}")), args(&[(7, ConstRef)]));
        assert_eq!(sig(&format!("__ZN3Foo3blkERK{S}U13block_pointerFvNS0_10shared_ptrIS_EEE")), args(&[(1, ConstRef)]));
        // a std::function by value goes by address; its own template argument holds the string's substitutions
        assert_eq!(
            sig("__ZN3Foo2fnENSt3__18functionIFvRKNS0_12basic_stringIcNS0_11char_traitsIcEENS0_9allocatorIcEEEEEEES9_"),
            args(&[(2, ConstRef)])
        );
        // a free function: no `this`; the second argument is the substitution for the string itself, by value
        assert_eq!(
            sig("__Z10sa_lengthsRKNSt3__112basic_stringIcNS_11char_traitsIcEENS_9allocatorIcEEEES5_"),
            certain(&[(0, ConstRef), (1, ByValue)])
        );
        // a template's name has its return type
        assert_eq!(
            sig("__ZNK3Foo3getIiEERKNSt3__112basic_stringIcNS1_11char_traitsIcEENS1_9allocatorIcEEEET_"),
            Some(StrSig { args: vec![], ret_ref: true, maybe_static: false })
        );
        // CoreLocationAgent's (KNOWN-ISSUES C3)
        assert_eq!(
            sig("__ZN18CLConnectionClient20setHandlerForMessageERKNSt3__112basic_stringIcNS0_11char_traitsIcEENS0_9allocatorIcEEEEU13block_pointerFvNS0_10shared_ptrI19CLConnectionMessageEEE"),
            args(&[(1, ConstRef)])
        );
        assert_eq!(
            sig("__ZN18CLConnectionClientC1ENSt3__112basic_stringIcNS0_11char_traitsIcEENS0_9allocatorIcEEEEPU28objcproto17OS_dispatch_queue8NSObject"),
            certain(&[(1, ByValue)])
        );
        assert_eq!(
            sig("__ZN19CLConnectionMessageC1ERKNSt3__112basic_stringIcNS0_11char_traitsIcEENS0_9allocatorIcEEEEPU25objcproto14NSSecureCoding11objc_object"),
            certain(&[(1, ConstRef)])
        );
    }

    #[test]
    fn leaves_what_it_cannot_place() {
        for n in [
            // a class by value before the string: its registers are unknown
            format!("__ZN3Foo6beforeEN2ns3BazERKNSt3__112basic_stringIcNS2_11char_traitsIcEENS2_9allocatorIcEEEE"),
            // past x7
            format!("__ZN3Foo5eightEiiiiiiiRK{S}"),
            // `ns` may be a namespace (no `this`) or a class (`this`): nothing says which
            format!("__ZN2ns5freefERK{S}"),
            // libc++'s own: rt/aot_cxx.cpp
            "__ZNSt3__112basic_stringIcNS_11char_traitsIcEENS_9allocatorIcEEEC1ERKS5_".into(),
            "__ZNSt13runtime_errorC1ERKNSt3__112basic_stringIcNS0_11char_traitsIcEENS0_9allocatorIcEEEE".into(),
            // no string at all
            "__ZN18CLConnectionClient11sendMessageENSt3__110shared_ptrI19CLConnectionMessageEEb".into(),
            "__ZNK19CLConnectionMessage4nameEv".into(),
            "_strlen".into(),
            "__ZdlPv".into(),
        ] {
            assert_eq!(sig(&n), None, "{n}");
        }
    }

    #[test]
    fn classes_from_the_imports() {
        assert_eq!(class_of("__ZN18CLConnectionClientD1Ev").as_deref(), Some("CLConnectionClient"));
        assert_eq!(class_of("__ZNK19CLConnectionMessage4nameEv").as_deref(), Some("CLConnectionMessage"));
        assert_eq!(class_of("__ZTVN2ns3BazE").as_deref(), Some("ns::Baz"));
        assert_eq!(class_of("__ZTI8SaClient").as_deref(), Some("SaClient"));
        assert_eq!(class_of(&format!("__ZN2ns5freefERK{S}")), None);
        assert_eq!(class_of("__ZN18CLConnectionClient5startEv"), None);
    }
}
