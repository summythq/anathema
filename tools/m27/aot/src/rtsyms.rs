//! `--check-rt DIR`: are these runtime objects new enough for this m27aot? A translated program binds whatever the
//! runtime lacks at load time, so a runtime older than m27aot passes every build step and then stops the PC at
//! launchd ("symbol not found '_aot_call_vafmt'"). tools/m27/online/package.sh asks this before it makes an image.

use crate::link::Obj;
use std::collections::HashSet;
use std::path::Path;

// NAMES: every aot_* name in this crate's sources (build.rs)
include!(concat!(env!("OUT_DIR"), "/aot_names.rs"));

/// The names that are not the runtime's: what the generated code of each program defines itself, and C types. A name
/// missing here makes the check refuse every runtime, which the tests and CI notice; it never lets one through.
const GENERATED: &[&str] = &[
    "aot_code_hi",
    "aot_code_lo",
    "aot_eh_sect",
    "aot_fent",
    "aot_ftab",
    "aot_icsig_cc",
    "aot_icsig_names",
    "aot_name",
    "aot_nftab",
    "aot_nicsig",
    "aot_nnoroom",
    "aot_noroom",
    "aot_nvariadic_sel",
    "aot_regarg_call",
    "aot_stubs",
    "aot_stubs_hi",
    "aot_stubs_lo",
    "aot_swdoors",
    "aot_tlv_sect",
    "aot_va",
    "aot_variadic_sel",
    "aot_xstr",
];

/// What translated code may take from the runtime, with either backend.
fn needed() -> impl Iterator<Item = &'static str> {
    NAMES.iter().copied().filter(|n| !GENERATED.contains(n))
}

fn missing(defined: &HashSet<String>) -> Vec<String> {
    needed().map(|n| format!("_{n}")).filter(|n| !defined.contains(n)).collect()
}

pub fn check(dir: &Path) -> Result<(), String> {
    let mut defined = HashSet::new();
    for f in crate::RT_FILES {
        let o = dir.join(format!("{f}.o"));
        // the C++ part defines none of these names, and --build-rt leaves it out without libc++'s headers
        if f == "aot_cxx.cpp" && !o.exists() {
            continue;
        }
        let data = std::fs::read(&o).map_err(|e| format!("{}: {e}", o.display()))?;
        defined.extend(Obj::parse(data).map_err(|e| format!("{}: {e}", o.display()))?.defined().map(str::to_string));
    }
    let miss = missing(&defined);
    if miss.is_empty() {
        println!("runtime objects in {}: all {} symbols this m27aot can use are there", dir.display(), needed().count());
        return Ok(());
    }
    Err(format!(
        "the runtime objects in {} do not define {}, which programs translated by this m27aot can call (one that does would not start). Build the runtime from the same commit as m27aot, on a Mac (tools/m27/rt-manifest.sh)",
        dir.display(),
        miss.join(", ")
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_backends_and_the_assembly_are_listed() {
        let n: Vec<_> = needed().collect();
        // the C glue and Cranelift, only Cranelift, only the entry stubs' assembly, the glue's relocations, an alias
        for f in ["aot_call_vafmt", "aot_x_h2f", "aot_enter", "aot_enter_typed", "aot_nexttowardf"] {
            assert!(n.contains(&f), "{f} not in {n:?}");
        }
        assert!(!n.contains(&"aot_abi"), "a file name");
    }

    /// The runtime's sources define every name on the list and none of those left out of it.
    #[test]
    fn the_list_is_what_the_runtime_defines() {
        let rt = Path::new(env!("CARGO_MANIFEST_DIR")).join("rt");
        let text: Vec<String> = crate::RT_FILES.iter().map(|f| std::fs::read_to_string(rt.join(f)).unwrap()).collect();
        let defines = |name: &str| {
            text.iter().flat_map(|t| t.lines()).any(|l| {
                if l.starts_with(&format!("_{name}:")) {
                    return true;
                }
                let Some((before, after)) = l.split_once(name) else { return false };
                let word = before.ends_with([' ', '*']) && !before.starts_with([' ', '\t', '/', '#', '*']) && !before.starts_with("extern");
                word && ((after.starts_with('(') && !l.trim_end().ends_with(';')) || after.starts_with(" ="))
            })
        };
        let lacking: Vec<_> = needed().filter(|n| !defines(n)).collect();
        assert!(lacking.is_empty(), "not defined in rt/ (add what generated code defines itself to GENERATED): {lacking:?}");
        let wrong: Vec<_> = GENERATED.iter().filter(|n| defines(n)).collect();
        assert!(wrong.is_empty(), "defined in rt/, so not GENERATED: {wrong:?}");
    }

    #[test]
    fn an_older_runtime_is_named_and_a_newer_one_passes() {
        let mut d: HashSet<String> = needed().map(|n| format!("_{n}")).collect();
        d.insert("_aot_from_the_future".into());
        assert!(missing(&d).is_empty());
        d.remove("_aot_call_vafmt");
        assert_eq!(missing(&d), ["_aot_call_vafmt"]);
    }
}
