//! Lists every `aot_*` name this crate's sources mention, for `m27aot --check-rt` (src/rtsyms.rs). Both backends name
//! the runtime's functions in many places (C text, assembly text, Cranelift calls, relocations), so the list is read
//! from the sources themselves: a new call is in it without anyone having to remember.

use std::collections::BTreeSet;
use std::path::Path;

fn scan(dir: &Path, names: &mut BTreeSet<String>) {
    let mut files: Vec<_> = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().path()).collect();
    files.sort();
    for p in files {
        if p.is_dir() {
            scan(&p, names);
            continue;
        }
        // rtsyms.rs names symbols without emitting them
        if p.extension().is_none_or(|e| e != "rs") || p.ends_with("rtsyms.rs") {
            continue;
        }
        for line in std::fs::read_to_string(&p).unwrap().lines().filter(|l| !l.trim_start().starts_with("//")) {
            // "\n_aot_x" in a string is the name _aot_x after a line break
            let line = line.replace("\\n", "  ").replace("\\t", "  ");
            let mut rest = line.as_str();
            while let Some(at) = rest.find(|c: char| c.is_ascii_alphanumeric() || c == '_') {
                let word = &rest[at..];
                let end = word.find(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).unwrap_or(word.len());
                let (word, after) = word.split_at(end);
                rest = after;
                // the runtime's source files are not symbols
                let file = [".c", ".cpp", ".s", ".h"].iter().any(|x| after.strip_prefix(x).is_some_and(|r| !r.starts_with(|c: char| c.is_ascii_alphanumeric())));
                let name = word.strip_prefix('_').unwrap_or(word);
                if name.len() > 4 && name.starts_with("aot_") && !file {
                    names.insert(name.to_string());
                }
            }
        }
    }
}

fn main() {
    println!("cargo:rerun-if-changed=src");
    let mut names = BTreeSet::new();
    scan(Path::new("src"), &mut names);
    let out = Path::new(&std::env::var_os("OUT_DIR").unwrap()).join("aot_names.rs");
    std::fs::write(out, format!("const NAMES: &[&str] = &{names:?};\n").replace('{', "[").replace('}', "]")).unwrap();
}
