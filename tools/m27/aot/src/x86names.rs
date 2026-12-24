//! arm64 has a single ABI for each libSystem entry point, but x86_64 keeps legacy variants
//! under the plain names and the modern ones behind `$` suffixes. The arm64 plain name
//! always matches the x86_64 suffixed one: 64-bit inode stat/dirent/fts structs and the
//! 10.5+ select/daemon semantics. Binding the plain x86_64 name would hand arm code the
//! legacy struct layouts (st_flags at the wrong offset, 32-bit d_ino ...).
//! Exports checked against the x86_64 libsystem_c/kernel of the 27 caches. libapr's calls with an apr_finfo_t
//! (whose inode is an ino_t) have the same split (the SDK's libapr-1.tbd: the six `$INODE64` exports).

const ALIASES: &[(&str, &str)] = &[
    ("___opendir2", "___opendir2$INODE64"),
    ("__dyld_lazy_load", "_aot_dyld_lazy_load"), // rt/aot_rt.c: a library this macOS lacks
    ("__readdir_unlocked", "__readdir_unlocked$INODE64"),
    ("__seekdir", "__seekdir$INODE64"),
    ("_alphasort", "_alphasort$INODE64"),
    ("_apr_dir_open", "_apr_dir_open$INODE64"),
    ("_apr_dir_read", "_apr_dir_read$INODE64"),
    ("_apr_dir_rewind", "_apr_dir_rewind$INODE64"),
    ("_apr_file_info_get", "_apr_file_info_get$INODE64"),
    ("_apr_file_info_get_locked", "_apr_file_info_get_locked$INODE64"),
    ("_apr_stat", "_apr_stat$INODE64"),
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

/// `long double` is the 8-byte double on arm64 and the 16-byte x87 one on x86_64 (passed in memory,
/// returned in st0), so the x86_64 `long double` functions would read their arguments from the stack
/// where arm code left them in d0.., and return where it does not look. Their double twins take what
/// arm code passes and compute what the arm64 function does, whose long double is that same double.
/// nexttowardf has no twin (float, long double): the runtime's aot_nexttowardf takes the double.
/// Exports checked against the SDK's libsystem_m/libsystem_c stubs (arm64e and x86_64).
const LONG_DOUBLE: &[(&str, &str)] = &[
    ("___fpclassifyl", "___fpclassifyd"),
    ("___isfinitel", "___isfinited"),
    ("___isinfl", "___isinfd"),
    ("___isnanl", "___isnand"),
    ("___isnormall", "___isnormald"),
    ("___signbitl", "___signbitd"),
    ("_acoshl", "_acosh"),
    ("_acosl", "_acos"),
    ("_asinhl", "_asinh"),
    ("_asinl", "_asin"),
    ("_atan2l", "_atan2"),
    ("_atanhl", "_atanh"),
    ("_atanl", "_atan"),
    ("_cabsl", "_cabs"),
    ("_cacoshl", "_cacosh"),
    ("_cacosl", "_cacos"),
    ("_cargl", "_carg"),
    ("_casinhl", "_casinh"),
    ("_casinl", "_casin"),
    ("_catanhl", "_catanh"),
    ("_catanl", "_catan"),
    ("_cbrtl", "_cbrt"),
    ("_ccoshl", "_ccosh"),
    ("_ccosl", "_ccos"),
    ("_ceill", "_ceil"),
    ("_cexpl", "_cexp"),
    ("_cimagl", "_cimag"),
    ("_clogl", "_clog"),
    ("_conjl", "_conj"),
    ("_copysignl", "_copysign"),
    ("_coshl", "_cosh"),
    ("_cosl", "_cos"),
    ("_cpowl", "_cpow"),
    ("_cprojl", "_cproj"),
    ("_creall", "_creal"),
    ("_csinhl", "_csinh"),
    ("_csinl", "_csin"),
    ("_csqrtl", "_csqrt"),
    ("_ctanhl", "_ctanh"),
    ("_ctanl", "_ctan"),
    ("_erfcl", "_erfc"),
    ("_erfl", "_erf"),
    ("_exp2l", "_exp2"),
    ("_expl", "_exp"),
    ("_expm1l", "_expm1"),
    ("_fabsl", "_fabs"),
    ("_fdiml", "_fdim"),
    ("_floorl", "_floor"),
    ("_fmal", "_fma"),
    ("_fmaxl", "_fmax"),
    ("_fminl", "_fmin"),
    ("_fmodl", "_fmod"),
    ("_frexpl", "_frexp"),
    ("_hypotl", "_hypot"),
    ("_ilogbl", "_ilogb"),
    ("_ldexpl", "_ldexp"),
    ("_lgammal", "_lgamma"),
    ("_lgammal_r", "_lgamma_r"),
    ("_llrintl", "_llrint"),
    ("_llroundl", "_llround"),
    ("_log10l", "_log10"),
    ("_log1pl", "_log1p"),
    ("_log2l", "_log2"),
    ("_logbl", "_logb"),
    ("_logl", "_log"),
    ("_lrintl", "_lrint"),
    ("_lroundl", "_lround"),
    ("_modfl", "_modf"),
    ("_nanl", "_nan"),
    ("_nearbyintl", "_nearbyint"),
    ("_nextafterl", "_nextafter"),
    ("_nexttoward", "_nextafter"),
    ("_nexttowardf", "_aot_nexttowardf"),
    ("_nexttowardl", "_nextafter"),
    ("_powl", "_pow"),
    ("_remainderl", "_remainder"),
    ("_remquol", "_remquo"),
    ("_rintl", "_rint"),
    ("_roundl", "_round"),
    ("_scalblnl", "_scalbln"),
    ("_scalbnl", "_scalbn"),
    ("_sinhl", "_sinh"),
    ("_sinl", "_sin"),
    ("_sqrtl", "_sqrt"),
    ("_strtold", "_strtod"),
    ("_strtold_l", "_strtod_l"),
    ("_tanhl", "_tanh"),
    ("_tanl", "_tan"),
    ("_tgammal", "_tgamma"),
    ("_truncl", "_trunc"),
    ("_wcstold", "_wcstod"),
    ("_wcstold_l", "_wcstod_l"),
];

/// The x86_64 symbol with the arm64 semantics of `name`.
pub fn x86_name(name: &str) -> String {
    for t in [ALIASES, LONG_DOUBLE] {
        if let Ok(i) = t.binary_search_by(|e| e.0.cmp(name)) {
            return t[i].1.to_string();
        }
    }
    name.to_string()
}

/// The arm64 names that bind to the x86_64 symbol `name` (several long double functions share one twin).
pub fn arm_names(name: &str) -> impl Iterator<Item = &'static str> + '_ {
    ALIASES.iter().chain(LONG_DOUBLE).filter(move |e| e.1 == name).map(|e| e.0)
}

#[cfg(test)]
mod tests {
    #[test]
    fn sorted() {
        assert!(super::ALIASES.windows(2).all(|w| w[0].0 < w[1].0));
        assert_eq!(super::x86_name("_stat"), "_stat$INODE64");
        assert_eq!(super::x86_name("_open"), "_open");
        assert_eq!(super::x86_name("_apr_stat"), "_apr_stat$INODE64");
        assert!(super::LONG_DOUBLE.windows(2).all(|w| w[0].0 < w[1].0));
        assert_eq!(super::x86_name("_sqrtl"), "_sqrt");
        assert_eq!(super::x86_name("_strtold_l"), "_strtod_l");
        assert_eq!(super::arm_names("_nextafter").collect::<Vec<_>>(), ["_nextafterl", "_nexttoward", "_nexttowardl"]);
    }
}
