//! The part of Swift's symbol mangling (`$s...`) that says what a function takes: functions, initializers, accessors and
//! subscripts, and the types in their parameters. Written from the published grammar (docs/ABI/Mangling.rst of the Swift
//! project). The mangling is postfix: operators take their operands from a stack. Anything outside that part gives None.

use std::rc::Rc;

pub type P = Rc<N>;

#[derive(Debug, PartialEq)]
pub enum N {
    Ident(String),
    Module(String),
    /// class C, struct V, enum O, protocol P, type alias a; its context and name
    Nominal(char, P, String),
    /// a generic type and its arguments, the outermost context's first
    Bound(P, Vec<P>),
    Tuple(Vec<P>),
    /// `any P & Q`: the protocols, and whether it is known to hold an object only (AnyObject or a superclass)
    Existential(Vec<P>, bool),
    /// a function value, 'c' with a context, 'C' a C function pointer, 'B' an Objective-C block
    Func(char, P, P, Vec<Note>),
    Metatype(P),
    ExistentialMetatype(P),
    InOut(P),
    /// a type only known at run time: a generic parameter, an associated or an opaque type
    Generic,
    Builtin(char),
    Extension(P),
    /// a generic signature: how many values it can add to a call at most
    Sig(u32),
    Requirement,
    /// 'F' function, 'C' allocating and 'c' plain initializer, 'v' variable, 'i' subscript; context, type, signature
    Entity(char, P, P, u32),
    /// an accessor of a variable or subscript
    Accessor(char, P),
    Static(P),
    Thunk(P),
    Empty,
    First,
    Variadic,
    Note(Note),
}

#[derive(Debug, PartialEq, Clone, Copy)]
pub enum Note {
    Async,
    Throws,
    Other,
}

fn is_type(n: &N) -> bool {
    use N::*;
    matches!(n, Nominal(..) | Bound(..) | Tuple(_) | Existential(..) | Func(..) | Metatype(_) | ExistentialMetatype(_) | InOut(_) | Generic | Builtin(_))
}

struct D<'a> {
    s: &'a [u8],
    at: usize,
    st: Vec<P>,
    subst: Vec<P>,
    words: Vec<String>,
}

/// The entity a symbol names, or None if it isn't one of those above.
pub fn demangle(name: &str) -> Option<P> {
    let s = name.trim_start_matches('_').strip_prefix("$s")?;
    let mut d = D { s: s.as_bytes(), at: 0, st: vec![], subst: vec![], words: vec![] };
    while d.at < d.s.len() {
        let n = d.op()?;
        d.st.push(n);
    }
    let n = d.st.pop()?;
    d.st.is_empty().then_some(n)
}

impl D<'_> {
    fn peek(&self) -> u8 {
        self.s.get(self.at).copied().unwrap_or(0)
    }
    fn next(&mut self) -> Option<u8> {
        self.at += 1;
        self.s.get(self.at - 1).copied()
    }
    fn eat(&mut self, c: u8) -> bool {
        let y = self.peek() == c;
        if y {
            self.at += 1;
        }
        y
    }
    fn natural(&mut self) -> Option<usize> {
        let from = self.at;
        while self.peek().is_ascii_digit() {
            self.at += 1;
        }
        std::str::from_utf8(&self.s[from..self.at]).ok()?.parse().ok().filter(|&n| n < 100_000)
    }
    fn index(&mut self) -> Option<usize> {
        if self.eat(b'_') {
            return Some(0);
        }
        let n = self.natural()?;
        self.eat(b'_').then_some(n + 1)
    }
    fn pop_if(&mut self, f: impl Fn(&N) -> bool) -> Option<P> {
        if f(self.st.last()?) { self.st.pop() } else { None }
    }
    fn ty(&mut self) -> Option<P> {
        self.pop_if(is_type)
    }
    fn sub(&mut self, n: N) -> Option<P> {
        let n = Rc::new(n);
        self.subst.push(n.clone());
        Some(n)
    }

    fn identifier(&mut self) -> Option<P> {
        let (mut subst, mut puny) = (false, false);
        if self.eat(b'0') {
            puny = self.eat(b'0');
            subst = !puny;
        }
        let mut id = String::new();
        loop {
            while subst && self.peek().is_ascii_alphabetic() {
                let c = self.next()?;
                subst = c.is_ascii_lowercase();
                id += self.words.get((c.to_ascii_lowercase() - b'a') as usize)?;
            }
            if self.eat(b'0') {
                break;
            }
            let n = self.natural().filter(|&n| n > 0)?;
            if puny {
                self.eat(b'_');
            }
            let part = std::str::from_utf8(self.s.get(self.at..self.at + n)?).ok()?;
            self.at += n;
            id += part;
            if !puny {
                let (b, mut start) = (part.as_bytes(), None);
                for i in 0..=b.len() {
                    let c = b.get(i).copied().unwrap_or(0);
                    if let Some(s) = start {
                        if c == b'_' || c == 0 || (!b[i - 1].is_ascii_uppercase() && c.is_ascii_uppercase()) {
                            if i - s >= 2 && self.words.len() < 26 {
                                self.words.push(part[s..i].to_string());
                            }
                            start = None;
                        }
                    }
                    if start.is_none() && !c.is_ascii_digit() && c != b'_' && c != 0 {
                        start = Some(i);
                    }
                }
            }
            if !subst {
                break;
            }
        }
        self.sub(N::Ident(id))
    }

    /// `A`: earlier parts again; all but the last are pushed here
    fn substitution(&mut self) -> Option<P> {
        let mut repeat = None;
        loop {
            let c = self.next()?;
            if c.is_ascii_alphabetic() {
                let n = self.subst.get((c.to_ascii_lowercase() - b'a') as usize)?.clone();
                for _ in 1..repeat.take().unwrap_or(1).min(2048) {
                    self.st.push(n.clone());
                }
                if c.is_ascii_uppercase() {
                    return Some(n);
                }
                self.st.push(n);
            } else if c == b'_' {
                // A_ is the 27th part, A0_ the one after it
                return self.subst.get(repeat.map_or(26, |n: usize| n + 27)).cloned();
            } else {
                self.at -= 1;
                repeat = Some(self.natural()?);
            }
        }
    }

    fn standard(&mut self) -> Option<P> {
        match self.peek() {
            b'o' => {
                self.at += 1;
                return Some(Rc::new(N::Module("__C".into())));
            }
            b'C' => {
                self.at += 1;
                return Some(Rc::new(N::Module("__C_Synthesized".into())));
            }
            b'g' => {
                self.at += 1;
                let t = self.ty()?;
                return self.sub(N::Bound(swift('O', "Optional"), vec![t]));
            }
            _ => {}
        }
        let repeat = if self.peek().is_ascii_digit() { self.natural()? } else { 1 };
        let second = self.eat(b'c');
        let c = self.next()?;
        let n = if second {
            match c {
                b'A' | b'F' | b'f' | b'h' | b'I' | b'i' => swift('P', "concurrency protocol"),
                b'M' => swift('C', "MainActor"),
                b'T' => swift('V', "Task"),
                b'S' => swift('V', "AsyncStream"),
                b's' => swift('V', "AsyncThrowingStream"),
                b'P' => swift('V', "TaskPriority"),
                b'C' => swift('V', "CheckedContinuation"),
                b'c' => swift('V', "UnsafeContinuation"),
                b'e' => swift('V', "UnownedSerialExecutor"),
                _ => return None,
            }
        } else {
            let name = match c {
                b'A' => "AutoreleasingUnsafeMutablePointer",
                b'a' => "Array",
                b'b' => "Bool",
                b'D' => "Dictionary",
                b'd' => "Double",
                b'f' => "Float",
                b'h' => "Set",
                b'I' => "DefaultIndices",
                b'i' => "Int",
                b'J' => "Character",
                b'N' => "ClosedRange",
                b'n' => "Range",
                b'O' => "ObjectIdentifier",
                b'P' => "UnsafePointer",
                b'p' => "UnsafeMutablePointer",
                b'R' => "UnsafeBufferPointer",
                b'r' => "UnsafeMutableBufferPointer",
                b'S' => "String",
                b's' => "Substring",
                b'u' => "UInt",
                b'V' => "UnsafeRawPointer",
                b'v' => "UnsafeMutableRawPointer",
                b'W' => "UnsafeRawBufferPointer",
                b'w' => "UnsafeMutableRawBufferPointer",
                b'q' => return Some(swift('O', "Optional")),
                _ if b"BEeFGHjKkLlMmQTtUXxYyZz".contains(&c) => return Some(swift('P', "standard protocol")),
                _ => return None,
            };
            swift('V', name)
        };
        for _ in 1..repeat.min(2048) {
            self.st.push(n.clone());
        }
        Some(n)
    }

    fn module(&mut self) -> Option<P> {
        if let N::Ident(s) = &**self.st.last()? {
            let m = Rc::new(N::Module(s.clone()));
            self.st.pop();
            return Some(m);
        }
        self.pop_if(|n| matches!(n, N::Module(_)))
    }
    fn context(&mut self) -> Option<P> {
        self.module().or_else(|| {
            self.pop_if(|n| matches!(n, N::Nominal(..) | N::Bound(..) | N::Extension(_) | N::Entity(..) | N::Accessor(..) | N::Static(_)))
        })
    }
    fn ident(&mut self) -> Option<String> {
        match &*self.pop_if(|n| matches!(n, N::Ident(_)))? {
            N::Ident(s) => Some(s.clone()),
            _ => None,
        }
    }
    fn nominal(&mut self, k: char) -> Option<P> {
        let name = self.ident()?;
        let ctx = self.context()?;
        self.sub(N::Nominal(k, ctx, name))
    }

    fn func_type(&mut self, k: char) -> Option<P> {
        let mut notes = vec![];
        while let Some(N::Note(n)) = self.st.last().map(|n| &**n) {
            notes.push(*n);
            self.st.pop();
        }
        let mut list = || self.pop_if(|n| *n == N::Empty).map(|_| Rc::new(N::Tuple(vec![]))).or_else(|| self.ty());
        let (params, result) = (list()?, list()?);
        Some(Rc::new(N::Func(k, params, result, notes)))
    }
    /// the argument labels: one each, `_` for none, or a single `y` when no argument has one
    fn labels(&mut self, t: &N) -> Option<()> {
        let N::Func(_, params, ..) = t else { return Some(()) };
        if self.pop_if(|n| *n == N::Empty).is_some() {
            return Some(());
        }
        let n = if let N::Tuple(v) = &**params { v.len() } else { 1 };
        (0..n).try_for_each(|_| self.pop_if(|n| matches!(n, N::Ident(_) | N::First)).map(|_| ()))
    }
    fn sig(&mut self) -> u32 {
        match self.pop_if(|n| matches!(n, N::Sig(_))).as_deref() {
            Some(N::Sig(n)) => *n,
            _ => 0,
        }
    }
    fn accessor(&mut self, e: P) -> Option<P> {
        let c = self.next()?;
        match c {
            b'p' => Some(e),
            b'g' | b's' | b'M' | b'r' => Some(Rc::new(N::Accessor(c as char, e))),
            _ => None,
        }
    }

    fn generic_param(&mut self) -> Option<()> {
        if self.eat(b'z') || self.eat(b's') {
            return Some(());
        }
        if self.eat(b'd') {
            self.index()?;
        }
        self.index().map(|_| ())
    }
    /// the name of an associated type, with its protocol if that is given
    fn assoc(&mut self) -> Option<()> {
        if self.st.last().is_some_and(|n| is_type(n)) {
            self.protocol()?;
        }
        self.ident().map(|_| ())
    }
    fn assoc_path(&mut self) -> Option<()> {
        loop {
            let first = self.pop_if(|n| *n == N::First).is_some();
            self.assoc()?;
            if first {
                return Some(());
            }
        }
    }
    /// a protocol: an earlier one, or its context and name without a kind letter
    fn protocol(&mut self) -> Option<P> {
        if let Some(p) = self.pop_if(|n| matches!(n, N::Nominal('P', ..))) {
            return Some(p);
        }
        let name = self.ident()?;
        Some(Rc::new(N::Nominal('P', self.context()?, name)))
    }
    fn protocols(&mut self) -> Option<Vec<P>> {
        let mut v = vec![];
        if self.pop_if(|n| *n == N::Empty).is_none() {
            loop {
                let first = self.pop_if(|n| *n == N::First).is_some();
                v.push(self.protocol()?);
                if first {
                    break;
                }
            }
        }
        v.reverse();
        Some(v)
    }
    fn requirement(&mut self) -> Option<P> {
        let c = self.next()?;
        let (on, what) = match c {
            b'c' | b't' => ('a', 't'),
            b'C' | b'T' => ('p', 't'),
            b'b' | b's' => ('g', 't'),
            b'B' | b'S' => ('s', 't'),
            b'm' => ('a', 'l'),
            b'M' => ('p', 'l'),
            b'l' => ('g', 'l'),
            b'L' => ('s', 'l'),
            b'p' => ('a', 'p'),
            b'P' => ('p', 'p'),
            b'Q' => ('s', 'p'),
            b'v' | b'V' | b'h' | b'i' | b'I' | b'j' | b'J' => return None,
            _ => {
                self.at -= 1;
                ('g', 'p')
            }
        };
        match on {
            'g' => self.generic_param()?,
            's' => self.ty().map(|_| ())?,
            _ => {
                self.generic_param()?;
                if on == 'a' { self.assoc()? } else { self.assoc_path()? }
                self.sub(N::Generic);
            }
        }
        match what {
            't' => self.ty().map(|_| ())?,
            'p' => self.protocol().map(|_| ())?,
            _ => b"URNCDTB".contains(&self.next()?).then_some(())?,
        }
        Some(Rc::new(N::Requirement))
    }

    fn op(&mut self) -> Option<P> {
        if self.peek().is_ascii_digit() {
            return self.identifier();
        }
        let c = self.next()?;
        Some(match c {
            b'A' => return self.substitution(),
            b'S' => return self.standard(),
            b's' => Rc::new(N::Module("Swift".into())),
            b'C' | b'V' | b'O' | b'P' | b'a' => return self.nominal(c as char),
            b'y' => Rc::new(N::Empty),
            b'_' => Rc::new(N::First),
            b'd' => Rc::new(N::Variadic),
            b'x' => Rc::new(N::Generic),
            b'q' => {
                self.generic_param()?;
                Rc::new(N::Generic)
            }
            b'n' | b'h' => self.ty()?,
            b'z' => Rc::new(N::InOut(self.ty()?)),
            b'm' => Rc::new(N::Metatype(self.ty()?)),
            b'K' => Rc::new(N::Note(Note::Throws)),
            b'Y' => match self.next()? {
                b'a' => Rc::new(N::Note(Note::Async)),
                b'b' | b'T' | b'A' | b'C' => Rc::new(N::Note(Note::Other)),
                b'c' => {
                    self.ty()?;
                    Rc::new(N::Note(Note::Other))
                }
                b'K' => {
                    self.ty()?;
                    Rc::new(N::Note(Note::Throws))
                }
                b'i' | b'u' | b'd' | b'g' | b't' => self.ty()?,
                _ => return None,
            },
            b'c' => self.func_type('c')?,
            b'X' => match self.next()? {
                b'E' | b'A' | b'K' => self.func_type('c')?,
                b'C' => self.func_type('C')?,
                b'B' => self.func_type('B')?,
                b'D' => self.ty()?,
                b'l' => Rc::new(N::Existential(self.protocols()?, true)),
                b'c' => {
                    self.ty()?;
                    Rc::new(N::Existential(self.protocols()?, true))
                }
                b'p' => Rc::new(N::ExistentialMetatype(self.ty()?)),
                b'P' => {
                    loop {
                        let first = self.pop_if(|n| *n == N::First).is_some();
                        self.pop_if(|n| *n == N::Requirement)?;
                        if first {
                            break;
                        }
                    }
                    self.ty()?
                }
                _ => return None,
            },
            b'p' => Rc::new(N::Existential(self.protocols()?, false)),
            b't' => {
                let mut v = vec![];
                if self.pop_if(|n| *n == N::Empty).is_none() {
                    loop {
                        let first = self.pop_if(|n| *n == N::First).is_some();
                        let many = self.pop_if(|n| *n == N::Variadic).is_some();
                        self.ident();
                        let t = self.ty()?;
                        v.push(if many { Rc::new(N::Bound(swift('V', "Array"), vec![t])) } else { t });
                        if first {
                            break;
                        }
                    }
                }
                v.reverse();
                Rc::new(N::Tuple(v))
            }
            b'G' => {
                let mut args = vec![];
                loop {
                    while let Some(t) = self.ty() {
                        args.push(t);
                    }
                    if self.pop_if(|n| *n == N::Empty).is_some() {
                        break;
                    }
                    self.pop_if(|n| *n == N::First)?;
                }
                args.reverse();
                let t = self.pop_if(|n| matches!(n, N::Nominal(..)))?;
                return self.sub(N::Bound(t, args));
            }
            b'B' => match self.next()? {
                k @ (b'b' | b'o' | b'O' | b'p' | b'w') => Rc::new(N::Builtin(k as char)),
                _ => return None,
            },
            b'Q' => {
                match self.next()? {
                    b'r' => return Some(Rc::new(N::Generic)),
                    b'R' => {
                        self.index()?;
                        return Some(Rc::new(N::Generic));
                    }
                    b'a' => {
                        self.ident()?;
                        self.ty()?;
                    }
                    b'x' | b'z' => self.assoc()?,
                    b'X' | b'Z' => self.assoc_path()?,
                    b'y' => {
                        self.generic_param()?;
                        self.assoc()?
                    }
                    b'Y' => {
                        self.generic_param()?;
                        self.assoc_path()?
                    }
                    _ => return None,
                }
                return self.sub(N::Generic);
            }
            b'R' => self.requirement()?,
            b'l' | b'r' => {
                let mut n = 0;
                if c == b'r' {
                    while !self.eat(b'l') {
                        n += if self.eat(b'z') { 0 } else { self.index()? as u32 + 1 };
                    }
                } else {
                    n = 1;
                }
                while self.pop_if(|n| *n == N::Requirement).is_some() {
                    n += 1;
                }
                Rc::new(N::Sig(n))
            }
            b'u' => {
                // the signature goes along with the function type, for the initializer that takes both
                let n = self.sig();
                match &*self.ty()? {
                    N::Func(k, p, r, notes) => {
                        self.st.push(Rc::new(N::Sig(n)));
                        Rc::new(N::Func(*k, p.clone(), r.clone(), notes.clone()))
                    }
                    _ => return None,
                }
            }
            b'E' => {
                self.sig();
                self.module()?;
                Rc::new(N::Extension(self.pop_if(|n| matches!(n, N::Nominal(..)))?))
            }
            b'L' => {
                match self.next()? {
                    b'L' => {
                        self.ident()?;
                    }
                    b'a'..=b'j' | b'A'..=b'J' => {}
                    _ => return None,
                }
                self.pop_if(|n| matches!(n, N::Ident(_)))?
            }
            b'o' => {
                self.next()?;
                self.pop_if(|n| matches!(n, N::Ident(_)))?
            }
            b'F' => {
                let g = self.sig();
                let t = self.func_type('c')?;
                self.labels(&t)?;
                self.ident()?;
                Rc::new(N::Entity('F', self.context()?, t, g))
            }
            b'f' => {
                let k = self.next()?;
                if !matches!(k, b'C' | b'c') {
                    return None;
                }
                let t = self.ty()?;
                let g = self.sig();
                self.labels(&t)?;
                Rc::new(N::Entity(k as char, self.context()?, t, g))
            }
            b'v' => {
                let t = self.ty()?;
                self.labels(&t)?;
                self.ident()?;
                let e = Rc::new(N::Entity('v', self.context()?, t, 0));
                self.accessor(e)?
            }
            b'i' => {
                let t = self.pop_if(|n| matches!(n, N::Func(..)))?;
                let g = self.sig();
                self.labels(&t)?;
                let e = Rc::new(N::Entity('i', self.context()?, t, g));
                self.accessor(e)?
            }
            b'Z' => Rc::new(N::Static(self.pop_if(|n| matches!(n, N::Entity(..) | N::Accessor(..)))?)),
            // the thunk of a class or protocol method that calls through the table
            b'T' if self.eat(b'j') => Rc::new(N::Thunk(self.st.pop()?)),
            _ => return None,
        })
    }
}

pub fn swift(k: char, name: &str) -> P {
    Rc::new(N::Nominal(k, Rc::new(N::Module("Swift".into())), name.into()))
}

/// "Module.Outer.Name"
pub fn path(n: &N) -> String {
    match n {
        N::Module(m) => m.clone(),
        N::Nominal(_, c, name) => format!("{}.{name}", path(c)),
        N::Bound(n, _) | N::Extension(n) => path(n),
        _ => "?".into(),
    }
}
