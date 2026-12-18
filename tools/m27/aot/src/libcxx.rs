//! libc++.dylib exports that return a class in memory, by name: a non-template function's mangled name does not say
//! what it returns. arm64 passes the result address in x8, x86_64 as a hidden first argument (bridge::Kind::SretX8).
//! Paths and path iterators, file_status (it has a destructor of its own), space_info (24 bytes) and strings. Most of
//! them are rt/aot_cxx.cpp's, which converts the dylib's x86-layout results to the arm (alternate) layout.

/// sorted in byte order (binary search)
const SRET: &[&str] = &[
    "__ZNKSt3__110error_code7messageEv",
    "__ZNKSt3__115error_condition7messageEv",
    "__ZNKSt3__14__fs10filesystem4path16lexically_normalEv",
    "__ZNKSt3__14__fs10filesystem4path18lexically_relativeERKS2_",
    "__ZNKSt3__14__fs10filesystem4path3endEv",
    "__ZNKSt3__14__fs10filesystem4path5beginEv",
    "__ZNKSt3__16locale4nameEv",
    "__ZNSt3__14__fs10filesystem10__absoluteERKNS1_4pathEPNS_10error_codeE",
    "__ZNSt3__14__fs10filesystem11__canonicalERKNS1_4pathEPNS_10error_codeE",
    "__ZNSt3__14__fs10filesystem14__current_pathEPNS_10error_codeE",
    "__ZNSt3__14__fs10filesystem14__read_symlinkERKNS1_4pathEPNS_10error_codeE",
    "__ZNSt3__14__fs10filesystem16__symlink_statusERKNS1_4pathEPNS_10error_codeE",
    "__ZNSt3__14__fs10filesystem18__weakly_canonicalERKNS1_4pathEPNS_10error_codeE",
    "__ZNSt3__14__fs10filesystem21__temp_directory_pathEPNS_10error_codeE",
    "__ZNSt3__14__fs10filesystem7__spaceERKNS1_4pathEPNS_10error_codeE",
    "__ZNSt3__14__fs10filesystem8__statusERKNS1_4pathEPNS_10error_codeE",
];

pub fn returns_class(name: &str) -> bool {
    SRET.binary_search(&name).is_ok() || name.starts_with("__ZNSt3__110to_wstringE")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sorted() {
        assert!(SRET.windows(2).all(|w| w[0] < w[1]));
    }

    #[test]
    fn names() {
        assert!(returns_class("__ZNSt3__14__fs10filesystem11__canonicalERKNS1_4pathEPNS_10error_codeE"));
        assert!(returns_class("__ZNSt3__14__fs10filesystem8__statusERKNS1_4pathEPNS_10error_codeE"));
        assert!(returns_class("__ZNKSt3__14__fs10filesystem4path5beginEv"));
        assert!(returns_class("__ZNSt3__110to_wstringEi"));
        // a bool, a uintmax_t, a reference
        assert!(!returns_class("__ZNSt3__14__fs10filesystem20__create_directoriesERKNS1_4pathEPNS_10error_codeE"));
        assert!(!returns_class("__ZNSt3__14__fs10filesystem11__file_sizeERKNS1_4pathEPNS_10error_codeE"));
        assert!(!returns_class("__ZNKSt3__14__fs10filesystem18directory_iterator13__dereferenceEv"));
    }

    #[test]
    fn bridged_as_sret() {
        use crate::bridge::{classify, Kind};
        for n in SRET {
            assert!(matches!(classify(n), Kind::SretX8), "{n}");
        }
        // a path constructor is still a constructor (it returns `this` on arm64)
        assert!(matches!(
            classify("__ZNSt3__14__fs10filesystem18directory_iteratorC1ERKNS1_4pathEPNS_10error_codeENS1_17directory_optionsE"),
            Kind::ReturnsThis
        ));
    }
}
