//! The brand faces ship inside the program (all three are OFL, licences in fonts/) and are registered with fontconfig
//! before GTK starts, so Pango finds them without anything being installed on the PC.

use std::ffi::CString;
use std::os::raw::{c_char, c_int, c_void};

#[link(name = "fontconfig")]
extern "C" {
    fn FcConfigAppFontAddFile(config: *mut c_void, file: *const c_char) -> c_int;
}

const FONTS: [(&str, &[u8]); 5] = [
    ("EBGaramondCond.ttf", include_bytes!("../fonts/EBGaramondCond.ttf")),
    ("EBGaramond.ttf", include_bytes!("../fonts/EBGaramond.ttf")),
    ("PixelifySans.ttf", include_bytes!("../fonts/PixelifySans.ttf")),
    ("PixelifySans-600.ttf", include_bytes!("../fonts/PixelifySans-600.ttf")),
    ("MartianMono.ttf", include_bytes!("../fonts/MartianMono.ttf")),
];

pub fn register() {
    let base = std::env::var_os("XDG_RUNTIME_DIR").or_else(|| std::env::var_os("TMPDIR")).map(std::path::PathBuf::from).unwrap_or_else(|| "/tmp".into());
    let dir = base.join(format!("anathema-fonts-{}", std::process::id()));
    if std::fs::create_dir_all(&dir).is_err() {
        return;
    }
    for (name, bytes) in FONTS {
        let p = dir.join(name);
        if std::fs::write(&p, bytes).is_err() {
            continue;
        }
        if let Ok(c) = CString::new(p.to_string_lossy().as_bytes()) {
            // SAFETY: a valid NUL-terminated path; a null config means the current one
            unsafe { FcConfigAppFontAddFile(std::ptr::null_mut(), c.as_ptr()) };
        }
    }
    // fontconfig has read the files by now only lazily: keep them until exit
    FONT_DIR.set(dir).ok();
}

static FONT_DIR: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();

pub fn cleanup() {
    if let Some(d) = FONT_DIR.get() {
        let _ = std::fs::remove_dir_all(d);
    }
}
