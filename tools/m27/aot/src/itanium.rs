//! The little of the Itanium C++ name mangling the bridges need: is this symbol a constructor or destructor?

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
