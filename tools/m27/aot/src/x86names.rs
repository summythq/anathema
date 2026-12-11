//! arm64 has a single ABI for each libSystem entry point, but x86_64 keeps legacy variants
//! under the plain names and the modern ones behind `$` suffixes. The arm64 plain name
//! always matches the x86_64 suffixed one: 64-bit inode stat/dirent/fts structs and the
//! 10.5+ select/daemon semantics. Binding the plain x86_64 name would hand arm code the
//! legacy struct layouts (st_flags at the wrong offset, 32-bit d_ino ...).
//! Exports checked against the x86_64 libsystem_c/kernel of the 27 caches.

const ALIASES: &[(&str, &str)] = &[
    ("___opendir2", "___opendir2$INODE64"),
    ("__readdir_unlocked", "__readdir_unlocked$INODE64"),
    ("__seekdir", "__seekdir$INODE64"),
    ("_alphasort", "_alphasort$INODE64"),
    ("_daemon", "_daemon$1050"),
    ("_fdopendir", "_fdopendir$INODE64"),
    ("_fdscandir", "_fdscandir$INODE64"),
    ("_fdscandir_b", "_fdscandir_b$INODE64"),
    ("_fstat", "_fstat$INODE64"),
    ("_fstatat", "_fstatat$INODE64"),
    ("_fstatfs", "_fstatfs$INODE64"),
    ("_fstatx_np", "_fstatx_np$INODE64"),
    ("_fts_children", "_fts_children$INODE64"),
    ("_fts_close", "_fts_close$INODE64"),
    ("_fts_open", "_fts_open$INODE64"),
    ("_fts_open_b", "_fts_open_b$INODE64"),
    ("_fts_read", "_fts_read$INODE64"),
    ("_fts_set", "_fts_set$INODE64"),
    ("_ftw", "_ftw$INODE64"),
    ("_getfsstat", "_getfsstat$INODE64"),
    ("_getmntinfo", "_getmntinfo$INODE64"),
    ("_getmntinfo_r_np", "_getmntinfo_r_np$INODE64"),
    ("_glob", "_glob$INODE64"),
    ("_glob_b", "_glob_b$INODE64"),
    ("_lstat", "_lstat$INODE64"),
    ("_lstatx_np", "_lstatx_np$INODE64"),
    ("_nftw", "_nftw$INODE64"),
    ("_opendir", "_opendir$INODE64"),
    ("_pselect", "_pselect$1050"),
    ("_readdir", "_readdir$INODE64"),
    ("_readdir_r", "_readdir_r$INODE64"),
    ("_rewinddir", "_rewinddir$INODE64"),
    ("_scandir", "_scandir$INODE64"),
    ("_scandir_b", "_scandir_b$INODE64"),
    ("_scandirat", "_scandirat$INODE64"),
    ("_scandirat_b", "_scandirat_b$INODE64"),
    ("_seekdir", "_seekdir$INODE64"),
    ("_select", "_select$1050"),
    ("_stat", "_stat$INODE64"),
    ("_statfs", "_statfs$INODE64"),
    ("_statx_np", "_statx_np$INODE64"),
    ("_telldir", "_telldir$INODE64"),
];

/// The x86_64 symbol with the arm64 semantics of `name`.
pub fn x86_name(name: &str) -> String {
    match ALIASES.binary_search_by(|e| e.0.cmp(name)) {
        Ok(i) => ALIASES[i].1.to_string(),
        Err(_) => name.to_string(),
    }
}

/// The arm64 name an aliased x86_64 symbol came from.
pub fn arm_name(name: &str) -> &str {
    ALIASES.iter().find(|e| e.1 == name).map(|e| e.0).unwrap_or(name)
}

#[cfg(test)]
mod tests {
    #[test]
    fn sorted() {
        assert!(super::ALIASES.windows(2).all(|w| w[0].0 < w[1].0));
        assert_eq!(super::x86_name("_stat"), "_stat$INODE64");
        assert_eq!(super::x86_name("_open"), "_open");
    }
}
