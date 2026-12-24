//! Checks each kext's imports against what Apple's linker lets it see: the KPI symbol sets of the
//! System.kext pseudo kexts (com.apple.kpi.*) and the exports of the kexts it names in
//! OSBundleLibraries, and their libraries in turn (Apple's own IOAHCIBlockStorage takes
//! `_get_bsdtask_info` from kpi.unsupported that way). `link` itself falls back to the whole kernel
//! symbol table and to every kext in the collection, so a private kernel symbol links fine here and
//! is refused by kmutil. This only reports; it never changes what a symbol resolves to. Mirrors
//! `kpi_check` in kcbuild.py.

use crate::macho::Macho;
use anyhow::Result;
use std::collections::{BTreeMap, HashMap, HashSet};

/// The old "link against the whole kernel" library. kxld still honours it, so a kext that names
/// it may use any kernel symbol.
pub const WHOLE_KERNEL: &str = "com.apple.kernel";

const N_EXT: u8 = 0x01;
const N_TYPE: u8 = 0x0e;
const N_UNDF: u8 = 0x00;
const N_INDR: u8 = 0x0a;

/// What each library in the collection lets its dependents import.
#[derive(Debug, Default)]
pub struct Libraries {
    /// KPI symbol sets, by the pseudo kext's bundle id
    pub sets: BTreeMap<String, HashSet<String>>,
    /// exported symbols of the linked kexts, by bundle id
    pub kexts: BTreeMap<String, HashSet<String>>,
}

impl Libraries {
    fn provides(&self, lib: &str, sym: &str) -> bool {
        self.sets.get(lib).or_else(|| self.kexts.get(lib)).is_some_and(|s| s.contains(sym))
    }
    /// The library to add for `sym`: a KPI set when one has it, else a kext.
    fn provider(&self, sym: &str) -> Option<&str> {
        self.sets.iter().chain(self.kexts.iter()).find(|(_, s)| s.contains(sym)).map(|(k, _)| k.as_str())
    }
}

/// Where a symbol a kext may not import came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Found {
    /// in the kernel symbol table and in no KPI set or library
    Kernel,
    /// exported by this library, which neither the kext nor its libraries name
    Undeclared(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Violation {
    pub kext: String,
    pub symbol: String,
    pub found: Found,
}

impl Violation {
    pub fn line(&self) -> String {
        let why = match &self.found {
            Found::Kernel => "kernel only, in no KPI set".to_string(),
            Found::Undeclared(l) => format!("in {l}, not in OSBundleLibraries"),
        };
        format!("   {} {}: {why}", self.kext, self.symbol)
    }
}

/// The names a KPI symbol set file exports. Its symbol table holds only undefined and indirect
/// external entries; the kernel supplies the definitions.
pub fn symbol_set(m: &Macho) -> Result<HashSet<String>> {
    let n = m.symtab.map(|t| t[1]).unwrap_or(0);
    let mut out = HashSet::new();
    for i in 0..n {
        let s = m.sym_at(i)?;
        if s.n_type & N_EXT != 0 && matches!(s.n_type & N_TYPE, N_UNDF | N_INDR) {
            out.insert(s.name);
        }
    }
    Ok(out)
}

/// A kext's undefined external symbols (the dysymtab undef range), in table order, once each.
pub fn imports(m: &Macho) -> Result<Vec<String>> {
    let Some(dy) = m.dysymtab else { return Ok(Vec::new()) };
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for i in dy[4]..dy[4] + dy[5] {
        let s = m.sym_at(i)?;
        if s.n_type & N_TYPE == N_UNDF && seen.insert(s.name.clone()) {
            out.push(s.name);
        }
    }
    Ok(out)
}

/// The imports of `kext` that no library reachable through its OSBundleLibraries provides.
/// `closure` is its OSBundleLibraries plus their libraries in turn. Symbols nothing defines are left
/// out: the UNRESOLVED list already has them.
pub fn check(kext: &str, imports: &[String], closure: &[String], libs: &Libraries, kernel: &HashMap<String, u64>) -> Vec<Violation> {
    let whole_kernel = closure.iter().any(|l| l == WHOLE_KERNEL);
    let mut out = Vec::new();
    for sym in imports {
        if closure.iter().any(|l| libs.provides(l, sym)) || (whole_kernel && kernel.contains_key(sym)) {
            continue;
        }
        let found = if let Some(l) = libs.provider(sym) {
            Found::Undeclared(l.to_string())
        } else if kernel.contains_key(sym) {
            Found::Kernel
        } else {
            continue;
        };
        out.push(Violation { kext: kext.to_string(), symbol: sym.clone(), found });
    }
    out
}
