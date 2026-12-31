//! The install payload `root-apply` consumes (port of pipeline/50-payload.sh, gen_cache.py, resign_cache.py,
//! gen_credentials.py and gen_wallpaper_index.py).

use crate::ev;
use anyhow::{ensure, Context, Result};
use hmac::{Hmac, Mac};
use plist::{Dictionary, Value};
use sha2::{Digest, Sha256, Sha512};
use std::fs::{self, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;

const MAIN: &str = "System/Library/dyld/dyld_shared_cache_x86_64";
const DRIVERKIT: &str = "System/DriverKit/System/Library/dyld/dyld_shared_cache_x86_64";

struct Patch {
    /// suffix on the main cache ("", ".01", ".02" or ".04")
    file: &'static str,
    /// where `old` is, or [`FIND`]
    at: u64,
    old: &'static [u8],
    /// instead of `old`: the SHA-256 of all the bytes that `new` replaces
    old_sha256: Option<&'static str>,
    /// other bytes there are an error. false only for a patch with a hash that macOS runs without (it makes something
    /// faster): over other bytes that one is left out and the log says so
    must_fit: bool,
    new: &'static [u8],
    what: &'static str,
}

impl Patch {
    /// Whether to write `new` over `have`, the bytes at `at` in the cache file `rel`.
    fn wanted(&self, have: &[u8], rel: &str, at: u64) -> Result<bool> {
        if have == self.new {
            return Ok(false);
        }
        if let Some(hash) = self.old_sha256 {
            let same = format!("{:x}", Sha256::digest(have)) == hash;
            ensure!(same || !self.must_fit, "{rel}+{at}: other code than expected ({}); this is not the 27.3 {} cache", self.what, crate::fetch::BUILD);
            if !same {
                crate::ev::warn(self.left_out(rel, at));
            }
            return Ok(same);
        }
        ensure!(have.starts_with(self.old), "{rel}+{at}: unexpected bytes ({}); this is not the 27.3 {} cache", self.what, crate::fetch::BUILD);
        Ok(true)
    }

    fn left_out(&self, rel: &str, at: u64) -> String {
        format!("{rel}+{at}: other code than expected, Apple's stays as it is (left out: {})", self.what)
    }
}

/// Not at a known offset: `old` is a text that is in its file exactly once, and is looked for.
const FIND: u64 = u64::MAX;

macro_rules! patch {
    ($file:expr, $at:expr, $old:expr, $new:expr, $what:expr) => {
        Patch { file: $file, at: $at, old: &$old, old_sha256: None, must_fit: true, new: &$new, what: $what }
    };
    (sha256 $file:expr, $at:expr, $old:expr, $new:expr, $what:expr) => {
        Patch { file: $file, at: $at, old: &[], old_sha256: Some($old), must_fit: false, new: &$new, what: $what }
    };
    (must sha256 $file:expr, $at:expr, $old:expr, $new:expr, $what:expr) => {
        Patch { file: $file, at: $at, old: &[], old_sha256: Some($old), must_fit: true, new: &$new, what: $what }
    };
}

/// 27.3 26C62 (cache 2faf0e8b-2109-3e8d-a587-e0885e369d8f): the file offsets gen_cache.py's symbol lookup gives for its
/// sites, with the same expected bytes (tools/m27/r273/PORT-26C62.md). A new build needs new offsets here.
const PATCHES: [Patch; 25] = [
    patch!("", 127225696, [0x80, 0x3d, 0x16], [0x31, 0xc0, 0xc3], "fix40 CoreDisplay UseIOPresentment() -> false"),
    patch!("", 127452752, [0x80, 0xb8, 0x4c, 0x01, 0x00, 0x00, 0x01, 0x74, 0x0a], [0x80, 0xb8, 0x4c, 0x01, 0x00, 0x00, 0x01, 0x90, 0x90], "fix42 MetalDevice assert"),
    patch!("", 96375315, [0xe8, 0xc0, 0x30, 0xfa, 0xff, 0x41, 0x80, 0x7c, 0x24, 0x34, 0x01], [0x0f, 0x1f, 0x44, 0x00, 0x00, 0x41, 0x80, 0x7c, 0x24, 0x34, 0x01], "fix43 SkyLight display-state header decode"),
    patch!("", 96377426, [0x83, 0xbd, 0xf0, 0xfc, 0xff, 0xff, 0x05], [0x83, 0xbd, 0xf0, 0xfc, 0xff, 0xff, 0x7f], "fix45 mode gate"),
    patch!("", 96378826, [0x83, 0xbd, 0xd0, 0xfd, 0xff, 0xff, 0x04], [0x83, 0xbd, 0xd0, 0xfd, 0xff, 0xff, 0x7f], "fix45 record gate"),
    patch!("", 287489933, [0x0f, 0x84, 0x7b, 0x0f, 0x00, 0x00], [0x66, 0x0f, 0x1f, 0x44, 0x00, 0x00], "fix63 ogl prepare_layers_roi assert"),
    patch!("", 239422004, [0x55, 0x48, 0x89, 0xe5], [0xc3, 0x48, 0x89, 0xe5], "fix273o TCCAccessLaunchDisclosurePromptIfNeeded -> ret"),
    patch!("", 133768188, [0x85, 0xc0, 0x75, 0x10], [0x85, 0xc0, 0xeb, 0x10], "fix273y libxpc _xpc_objc_main sandbox_check trap skipped"),
    patch!("", 99429317, [0x84, 0xc0, 0x74, 0x2e], [0x84, 0xc0, 0xeb, 0x2e], "fix273cs SkyLight XSecureCursorPositionTakeAssertion refused"),
    patch!("", 99125678, [0x31, 0xc0, 0x48, 0x89, 0x44, 0x24, 0x28, 0xc7, 0x44, 0x24, 0x20, 0x00, 0x00, 0x00, 0x00, 0x48, 0x89, 0xdf, 0x44, 0x89, 0xf6, 0x45, 0x89, 0xfe, 0x44, 0x89, 0xea, 0x44, 0x89, 0xf9], [0x31, 0xc0, 0x48, 0x89, 0x44, 0x24, 0x28, 0x89, 0x44, 0x24, 0x20, 0x48, 0x89, 0xdf, 0x44, 0x89, 0xf6, 0x44, 0x89, 0xea, 0x44, 0x89, 0xf9, 0x80, 0xf9, 0x07, 0x75, 0x02, 0xb1, 0x04], "fix273hf SkyLight software screen capture has no half float: BGRA8"),
    patch!("", 99125808, [0x44, 0x89, 0xf2], [0x8b, 0x53, 0x50], "fix273hf SkyLight software capture IOSurface takes the format the surface holds"),
    // x86_64 only: a program often ended after CoreGraphics had refused a PDF, and a web view is refused every PDF that
    // isn't linearized at its first try. Without this call 10000 refusals pass and leak nothing.
    patch!("", 84627536, [0x4c, 0x89, 0xf7, 0xe8, 0xb6, 0x1d, 0x97, 0x00], [0x0f, 0x1f, 0x84, 0x00, 0x00, 0x00, 0x00, 0x00], "fix273pdf CoreGraphics: a refused PDF no longer ends the program"),
    patch!(".02", 8369072, [0x41, 0xff, 0xd7, 0x48, 0x89, 0x83, 0x70, 0x01, 0x00, 0x00], [0x31, 0xc0, 0x90, 0x48, 0x89, 0x83, 0x70, 0x01, 0x00, 0x00], "fix273sq SpotlightDaemon unimplemented compiledRankingFactsConfiguration send -> nil"),
    // An OpenGL surface without any area (0x0, 480x0) ended its program at the first frame: Telegram, seconds after its
    // start. It gets the bits of one pixel now, so the software renderer has something to lock, to draw into and to give
    // back when the surface gets a size. No check is relaxed. gen_cache.py explains the code.
    patch!(must sha256 "", 95102949, "2fb06c8821cdf07d93a643e4b0016b37ec6f18476d2e2696b29296e2e31b9e65", [0x48, 0xb8, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xf0, 0x3f, 0x66, 0x48, 0x0f, 0x6e, 0xd0, 0xf2, 0x0f, 0x10, 0x45, 0x80, 0xf2, 0x0f, 0x5f, 0xc2, 0xf2, 0x0f, 0x10, 0x4d, 0x90, 0xf2, 0x0f, 0x5f, 0xca, 0xf2, 0x0f, 0x11, 0x4d, 0x90, 0x75, 0x4c, 0xf2, 0x48, 0x0f, 0x2c, 0xf0, 0xf2, 0x48, 0x0f, 0x2c, 0xd1, 0xeb, 0x1e, 0xcc, 0xcc, 0xcc, 0xcc, 0xcc, 0xcc, 0xcc, 0xcc, 0xcc, 0xcc, 0xcc, 0xcc, 0xcc, 0xcc, 0xcc, 0xcc, 0xcc, 0xcc, 0xcc, 0xcc, 0xcc, 0xcc, 0xcc, 0xcc, 0xcc, 0xcc, 0xcc, 0xcc, 0xcc, 0xcc], "fix273gl SkyLight: an empty window lends OpenGL one pixel to draw into"),
    // SECURITY, an accepted relaxed check (PROGRESS.md 2026-12-16): nothing is sandboxed here (fix273m), so no app extension
    // has a container and all of them died with "plugin has invalid sandbox or container: error 22". A missing container is
    // accepted only when the extension's own program is under /System (not /System/Volumes), where only root can put one.
    // Every other extension is refused as before. gen_cache.py explains the code.
    patch!("", 268039595, [0xbf, 0x04, 0x00, 0x00, 0x00, 0xe8, 0xa5, 0xfe, 0x10, 0x00, 0x48, 0x89, 0xc7, 0xe8, 0x0d, 0xfe, 0x10, 0x00, 0x49, 0x89, 0xc6, 0x48, 0x89, 0xc7, 0xbe, 0x10, 0x00, 0x00, 0x00, 0xe8, 0x4b, 0xfe, 0x10, 0x00, 0x84, 0xc0, 0x0f, 0x85, 0x67, 0x01, 0x00, 0x00, 0x4c, 0x89, 0xf7, 0xff, 0x15, 0x12, 0x5f, 0x0b, 0x30, 0x31, 0xdb, 0xeb, 0x13], [0xe8, 0x80, 0xa9, 0x69, 0xf3, 0x99, 0xb6, 0x04, 0x97, 0x4c, 0x89, 0xf6, 0xe8, 0x1e, 0xbc, 0x69, 0xf3, 0x91, 0xe3, 0x17, 0x48, 0xb8, 0x2f, 0x53, 0x79, 0x73, 0x74, 0x65, 0x6d, 0x2f, 0x49, 0x39, 0x06, 0x0f, 0x94, 0xc3, 0x41, 0x80, 0x7e, 0x08, 0x56, 0x75, 0x02, 0x31, 0xdb, 0xeb, 0x1b, 0x90, 0x90, 0x90, 0x90, 0x90, 0x90, 0x90, 0x90], "fix273pk ExtensionFoundation /System extension without a sandbox container accepted"),
    patch!("", 403782298, [0xbf, 0x04, 0x00, 0x00, 0x00, 0xe8, 0x7c, 0xe5, 0xfd, 0xff, 0x48, 0x89, 0xc7, 0xe8, 0xc2, 0x7a, 0x01, 0x00, 0x49, 0x89, 0xc6, 0x48, 0x89, 0xc7, 0xbe, 0x10, 0x00, 0x00, 0x00, 0xe8, 0xf4, 0x7a, 0x01, 0x00, 0x84, 0xc0, 0x0f, 0x85, 0x6b, 0x01, 0x00, 0x00, 0x4c, 0x89, 0xf7, 0xff, 0x15, 0x23, 0x1a, 0xf4, 0x27, 0x45, 0x31, 0xe4, 0xeb, 0x14], [0xe8, 0x91, 0x64, 0x52, 0xeb, 0x99, 0xb6, 0x04, 0x97, 0x4c, 0x8d, 0xb5, 0xd0, 0xfb, 0xff, 0xff, 0x4c, 0x89, 0xf6, 0xe8, 0x28, 0x77, 0x52, 0xeb, 0x91, 0xe3, 0x18, 0x48, 0xb8, 0x2f, 0x53, 0x79, 0x73, 0x74, 0x65, 0x6d, 0x2f, 0x49, 0x39, 0x06, 0x41, 0x0f, 0x94, 0xc4, 0x41, 0x80, 0x7e, 0x08, 0x56, 0x75, 0x03, 0x45, 0x31, 0xe4, 0xeb, 0x14], "fix273pk PlugInKit /System extension without a sandbox container accepted"),
    // Without Metal the mask of every highlight line in an app icon was made at the icon's design size (about 1024 pixels)
    // and then shrunk, most of the time an icon takes. It is made at the scale it is drawn with now, but never below 1/4.
    // gen_cache.py explains the code.
    patch!(sha256 "", 441285948, "5436c29c99cb5228b272595f7f2bfe99a04c32a9c64aa731e66cfc43c26b393b", [0x49, 0x8b, 0x37, 0x48, 0x8d, 0xbd, 0xb0, 0xfa, 0xff, 0xff, 0xe8, 0xcd, 0x37, 0x12, 0x00, 0x66, 0x0f, 0x5a, 0x00, 0x0f, 0x59, 0xc0, 0xf2, 0x0f, 0x7c, 0xc0, 0xb9, 0x00, 0x00, 0x80, 0x3d, 0xf3, 0x0f, 0x5f, 0x05, 0xf4, 0xff, 0xff, 0xff, 0xf3, 0x0f, 0x51, 0xc0, 0x0f, 0x5a, 0xc0, 0x0f, 0x11, 0x00, 0x66, 0x0f, 0xc6, 0xc0, 0x01, 0x0f, 0x11, 0x40, 0x10, 0x90], "fix273im RenderBox makes the line masks of icons at the size they are drawn"),
    // the processor's own name where AppleSystemInfo's table of Apple's chips says "Unknown": the whole of CopyCPUKind
    // is replaced by tools/m27/r273/pipeline/cpuname.c. The expected bytes are only the beginning of what it replaces.
    Patch { file: ".01", at: 381049128, old: &[0x55, 0x48, 0x89, 0xe5, 0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x53, 0x48, 0x83, 0xec, 0x18, 0x41, 0x89, 0xfd, 0x48, 0x8b, 0x05, 0x9d], old_sha256: None, must_fit: true, new: include_bytes!("../../../tools/m27/r273/pipeline/cpuname.26C62.bin"), what: "fix273cn AppleSystemInfo processor name from the processor" },
    // SECURITY, this tightens a check: Security.framework leaves out the contents of a bundle on the root file system, on a
    // Mac the sealed system volume. Anathema has one volume, so no app's contents were checked. Security's import of
    // statfs goes to tools/m27/r273/pipeline/sysfolders.c now, which leaves the mark of the root file system only on files
    // in the system folders. The code lies in the zeros behind Security, the six bytes are the linker's stub (jmp *slot).
    Patch { file: "", at: 142047808, old: &[0; 628], old_sha256: None, must_fit: true, new: include_bytes!("../../../tools/m27/r273/pipeline/sysfolders.26C62.bin"), what: "fix273rf Security: only the system folders count as the root file system" },
    patch!("", 142046484, [0xff, 0x25, 0x3e, 0xb4, 0x8e, 0x37], [0xe9, 0x27, 0x05, 0x00, 0x00, 0x90], "fix273rf Security: only the system folders count as the root file system (its statfs stub)"),
    // without Metal, Core Image asks OpenGL, which waits for the window server; WindowServer itself (Safari's dark mode for
    // websites) waited for ever. Inside WindowServer, and only there, it now draws in software. cisoft.py explains the code,
    // which lies in the zeros behind Core Image; the other patch is the call that leads to it.
    Patch { file: "", at: 499878720, old: &[0; 207], old_sha256: None, must_fit: true, new: include_bytes!("../../../tools/m27/r273/pipeline/cisoft.26C62.bin"), what: "fix273ci CoreImage: WindowServer draws in software without Metal, never with OpenGL" },
    patch!("", 493337625, [0xe8, 0xea, 0xd8, 0x0d, 0x00, 0x84, 0xc0, 0x0f, 0x84, 0x9d, 0x03, 0x00, 0x00], [0xe8, 0x22, 0xcf, 0x63, 0x00, 0x84, 0xc0, 0x0f, 0x84, 0x9d, 0x03, 0x00, 0x00], "fix273ci CoreImage: WindowServer draws in software without Metal, never with OpenGL (the call)"),
    // SWContext::create_surface_from_iosurface with the track_surface it lacks: WindowServer aborted when the lock screen
    // went dark. The expected bytes are only the beginning of what it replaces. gen_cache.py explains it.
    patch!("", 288569954, [0x55, 0x48, 0x89, 0xe5, 0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x53, 0x50, 0x83, 0xfe, 0x01, 0x75, 0x7b, 0x4c, 0x89, 0xc3, 0x41, 0x89], [0x55, 0x48, 0x89, 0xe5, 0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x53, 0x57, 0xff, 0xce, 0x75, 0x7c, 0x41, 0x89, 0xd7, 0x41, 0x89, 0xce, 0x4c, 0x89, 0xc3, 0x4c, 0x89, 0xc7, 0x31, 0xd2, 0xe8, 0xe5, 0xce, 0x20, 0x00, 0x85, 0xc0, 0x75, 0x65, 0x48, 0x89, 0xdf, 0xe8, 0x31, 0xce, 0x20, 0x00, 0x49, 0x89, 0xc4, 0x48, 0x89, 0xdf, 0xe8, 0x3e, 0xce, 0x20, 0x00, 0x49, 0x89, 0xc5, 0x48, 0x89, 0xdf, 0xe8, 0x57, 0xce, 0x20, 0x00, 0x6a, 0x00, 0x50, 0x48, 0x89, 0xdf, 0xe8, 0x8e, 0xce, 0x20, 0x00, 0x41, 0x89, 0xc1, 0x4c, 0x89, 0xe6, 0x4c, 0x89, 0xea, 0x44, 0x89, 0xf9, 0x45, 0x89, 0xf0, 0xe8, 0x74, 0xfe, 0xff, 0xff, 0x48, 0x85, 0xc0, 0x74, 0x25, 0x48, 0x89, 0x98, 0xc0, 0x00, 0x00, 0x00, 0x48, 0x89, 0xdf, 0x48, 0x89, 0xc3, 0xe8, 0xa1, 0xbd, 0x20, 0x00, 0x48, 0x8b, 0x7d, 0xd0, 0x48, 0x89, 0xde, 0xe8, 0xb1, 0x44, 0xf4, 0xff, 0x48, 0x89, 0xd8, 0xeb, 0x02, 0x31, 0xc0, 0x48, 0x8d, 0x65, 0xd8, 0x5b, 0x41, 0x5c, 0x41, 0x5d, 0x41, 0x5e, 0x41, 0x5f, 0x5d, 0xc3], "fix273fl QuartzCore software renderer tracks the surface of a flattened layer"),
    patch!("", 144140761, [0x9b, 0x04, 0x00, 0x00, 0x00], [0x1b, 0x48, 0x1b, 0xbc, 0xfa], "unwind273 libdispatch CIE personality -> ___objc_personality_v0"),
    // no CPU device in OpenCL, as on an arm64 Mac: without Metal, Core Image then draws with OpenGL in software
    // instead of libraries that dyld refuses (Preview's pictures were blank). gen_cache.py's opencl_site says it all.
    patch!(".04", FIND, *b"\0/System/Library/Frameworks/OpenCL.framework/Libraries/libcldcpuengine.dylib\0", *b"\0/System/Library/Frameworks/OpenCL.framework/Libraries/libxldcpuengine.dylib\0", "opencl273 OpenCL finds no CPU engine"),
];

/// Where `p` belongs in the file of `len` bytes. A patch with [`FIND`] is searched, in its old or its new form; anything
/// but one hit is an error, so another cache is never patched in a wrong place.
fn place(p: &Patch, rel: &str, len: u64, read: &mut dyn FnMut(u64, &mut [u8]) -> Result<()>) -> Result<u64> {
    if p.at != FIND {
        return Ok(p.at);
    }
    const STEP: usize = 1 << 22;
    let (n, mut hits, mut at) = (p.old.len(), Vec::new(), 0u64);
    let mut buf = vec![0u8; STEP + n - 1];
    while at < len {
        // each piece overlaps the next by one byte less than the text, so a hit is seen once and none is cut in two
        let have = buf.len().min((len - at) as usize);
        read(at, &mut buf[..have])?;
        hits.extend(buf[..have].windows(n).enumerate().filter(|(_, w)| *w == p.old || *w == p.new).map(|(i, _)| at + i as u64));
        at += STEP as u64;
    }
    ensure!(hits.len() == 1, "{rel}: {} is there {} times, not once; this is not the 27.3 {} cache", p.what, hits.len(), crate::fetch::BUILD);
    Ok(hits[0])
}

/// The patches of the cache file `rel`. `gpu` (`--gpu`): fix40 stays out and CoreDisplay's vendor byte goes in.
fn patches(rel: &str, gpu: bool) -> Vec<&'static Patch> {
    let of = |p: &&Patch| format!("{MAIN}{}", p.file) == rel;
    let mut v: Vec<&'static Patch> = PATCHES.iter().filter(|p| !(gpu && p.at == FIX40_AT && p.file.is_empty())).filter(of).collect();
    v.extend(gpu.then_some(&VENDOR).filter(of));
    v
}

fn caches() -> Vec<String> {
    let mut v = vec![MAIN.to_string()];
    v.extend((1..=6).map(|i| format!("{MAIN}.0{i}")));
    v.push(DRIVERKIT.to_string());
    v.push(format!("{DRIVERKIT}.symbols"));
    v
}

/// Copies the cache, applies the patches that belong to it and re-signs it.
fn cache(src: &crate::inputs::Loc, dst: &Path, rel: &str, patches: &[&Patch]) -> Result<()> {
    fs::create_dir_all(dst.parent().context("no parent")?)?;
    src.copy_to(dst)?;
    let mut perms = fs::metadata(dst)?.permissions();
    #[allow(clippy::permissions_set_readonly_false)]
    perms.set_readonly(false);
    fs::set_permissions(dst, perms)?;
    let mut f = OpenOptions::new().read(true).write(true).open(dst)?;
    for p in patches {
        // new may be longer than old, which then says how the replaced function begins
        let mut have = vec![0u8; p.new.len()];
        let len = f.metadata()?.len();
        let at = place(p, rel, len, &mut |at, buf| {
            f.seek(SeekFrom::Start(at))?;
            Ok(f.read_exact(buf)?)
        })?;
        f.seek(SeekFrom::Start(at))?;
        f.read_exact(&mut have)?;
        if p.wanted(&have, rel, at)? {
            f.seek(SeekFrom::Start(at))?;
            f.write_all(p.new)?;
        }
    }
    let len = f.metadata()?.len();
    let mut read = |at: u64, buf: &mut [u8]| -> Result<()> {
        f.seek(SeekFrom::Start(at))?;
        f.read_exact(buf)?;
        Ok(())
    };
    let (sig_off, sig, header) = resign(len, &mut read).with_context(|| format!("signing {rel}"))?;
    f.seek(SeekFrom::Start(sig_off))?;
    f.write_all(&sig)?;
    f.seek(SeekFrom::Start(0x30))?;
    f.write_all(&header)?;
    Ok(())
}

/// The same cache as [`cache`] makes, described instead of copied: the stock file in the inputs with the patches,
/// the new signature size and the new signature laid over it. root-apply places it from the description, and the
/// volume writer reads the stock bytes and the edits as it goes, so the 9.8 GB of patched copies never exist.
fn cache_described(src: &crate::inputs::Loc, dst: &Path, rel: &str, patches: &[&Patch]) -> Result<()> {
    use anathema_rootapply::tree::Patched;
    let base_len = src.len()?;
    let f = crate::root::open_readable(&src.path)?;
    let mut p = Patched { base: src.path.clone(), base_off: src.off, base_len, len: base_len, edits: Vec::new() };
    for x in patches {
        let mut have = vec![0u8; x.new.len()];
        let at = place(x, rel, base_len, &mut |at, buf| p.read_at(&f, at, buf))?;
        p.read_at(&f, at, &mut have)?;
        if x.wanted(&have, rel, at)? {
            p.edits.push((at, x.new.to_vec()));
        }
    }
    p.edits.sort();
    let (sig_off, sig, header) = {
        let mut read = |at: u64, buf: &mut [u8]| p.read_at(&f, at, buf);
        resign(base_len, &mut read).with_context(|| format!("signing {rel}"))?
    };
    for (at, b) in [(0x30, header.to_vec()), (sig_off, sig)] {
        let end = at + b.len() as u64;
        ensure!(p.edits.iter().all(|(o, e)| o + e.len() as u64 <= at || *o >= end), "{rel}: a patch overlaps the signature");
        p.len = p.len.max(end);
        p.edits.push((at, b));
    }
    p.edits.sort();
    fs::create_dir_all(dst.parent().context("no parent")?)?;
    let name = format!("{}{}", dst.file_name().context("no name")?.to_string_lossy(), Patched::SUFFIX);
    fs::write(dst.with_file_name(name), p.encode())?;
    Ok(())
}

fn be32(b: &[u8], at: usize) -> Result<u32> {
    Ok(u32::from_be_bytes(b.get(at..at + 4).context("signature blob is cut short")?.try_into()?))
}

/// The 4 KiB-page ad hoc code directory that replaces the 16 KiB-page one (the x86_64 kernel rejects the latter):
/// returns where the signature goes, the signature (padded) and the new signature size for the header at 0x30.
/// `read` gives the cache's bytes (already patched).
fn resign(len: u64, read: &mut dyn FnMut(u64, &mut [u8]) -> Result<()>) -> Result<(u64, Vec<u8>, [u8; 8])> {
    const PAGE: u64 = 4096;
    let mut header = vec![0u8; 0x1000];
    read(0, &mut header)?;
    let q = |at: usize| u64::from_le_bytes(header[at..at + 8].try_into().unwrap());
    let (sig_off, sig_size) = (q(0x28), q(0x30));
    ensure!(sig_size > 12 && sig_size < 64 << 20, "implausible code signature size {sig_size}");
    ensure!(sig_off + sig_size <= len, "the code signature runs past the end of the file");
    let mut sb = vec![0u8; sig_size as usize];
    read(sig_off, &mut sb)?;
    ensure!(be32(&sb, 0)? == 0xFADE_0CC0, "no embedded signature");
    let mut cd = None;
    let mut other: Vec<(u32, Vec<u8>)> = Vec::new();
    for i in 0..be32(&sb, 8)? as usize {
        let (slot, off) = (be32(&sb, 12 + 8 * i)?, be32(&sb, 16 + 8 * i)? as usize);
        let len = be32(&sb, off + 4)? as usize;
        let blob = sb.get(off..off + len).context("blob runs past the signature")?.to_vec();
        if slot == 0 {
            cd = Some(blob);
        } else {
            other.push((slot, blob));
        }
    }
    let cd = cd.context("no code directory")?;
    let hash_off = be32(&cd, 16)? as usize;
    let limit = be32(&cd, 32)? as u64;
    ensure!(cd[36] == 32 && cd[37] == 2, "the code directory is not sha256");
    ensure!(limit == sig_off, "code limit {limit} is not the signature offset {sig_off}");
    let pages = limit.div_ceil(PAGE);
    let mut head = cd[..hash_off].to_vec();
    let cd_len = hash_off as u64 + pages * 32;
    let count = 1 + other.len();
    let sb_len = 12 + 8 * count as u64 + cd_len + other.iter().map(|(_, b)| b.len() as u64).sum::<u64>();
    let padded = sb_len.div_ceil(16384) * 16384;
    // page 0 holds the header, so it is hashed with the size already in place
    header[0x30..0x38].copy_from_slice(&padded.to_le_bytes());
    let mut hashes = Vec::with_capacity((pages * 32) as usize);
    let mut buf = vec![0u8; 1 << 20];
    let mut done = 0;
    while done < limit {
        let n = (limit - done).min(buf.len() as u64) as usize;
        read(done, &mut buf[..n])?;
        if done == 0 {
            let h = n.min(header.len());
            buf[..h].copy_from_slice(&header[..h]);
        }
        for page in buf[..n].chunks(PAGE as usize) {
            hashes.extend_from_slice(&Sha256::digest(page));
        }
        done += n as u64;
    }
    head[4..8].copy_from_slice(&(cd_len as u32).to_be_bytes());
    head[28..32].copy_from_slice(&(pages as u32).to_be_bytes());
    head[39] = 12;
    head.extend(hashes);
    let mut index = Vec::new();
    let mut body = Vec::new();
    let start = 12 + 8 * count as u32;
    for (slot, blob) in std::iter::once((0u32, &head)).chain(other.iter().map(|(s, b)| (*s, b))) {
        index.extend_from_slice(&slot.to_be_bytes());
        index.extend_from_slice(&(start + body.len() as u32).to_be_bytes());
        body.extend_from_slice(blob);
    }
    let mut out = Vec::with_capacity(padded as usize);
    for w in [0xFADE_0CC0u32, sb_len as u32, count as u32] {
        out.extend_from_slice(&w.to_be_bytes());
    }
    out.extend(index);
    out.extend(body);
    ensure!(out.len() as u64 == sb_len, "signature length mismatch");
    out.resize(padded as usize, 0);
    Ok((sig_off, out, padded.to_le_bytes()))
}

const KC_KEY: [u8; 11] = [0x7D, 0x89, 0x52, 0x23, 0xD2, 0xBC, 0xDD, 0xEA, 0xA3, 0xB9, 0x1F];
const ITERATIONS: u32 = 45454;

fn random<const N: usize>() -> Result<[u8; N]> {
    let mut b = [0u8; N];
    getrandom::getrandom(&mut b).map_err(|e| anyhow::anyhow!("random: {e}"))?;
    Ok(b)
}

fn kcpassword(pw: &[u8]) -> Vec<u8> {
    let mut d = pw.to_vec();
    d.push(0);
    while d.len() % 12 != 0 {
        d.push(0);
    }
    d.iter().enumerate().map(|(i, b)| b ^ KC_KEY[i % KC_KEY.len()]).collect()
}

fn pbkdf2_sha512(pw: &[u8], salt: &[u8], rounds: u32, len: usize) -> Vec<u8> {
    let key = Hmac::<Sha512>::new_from_slice(pw).expect("any key length");
    let mut out = Vec::with_capacity(len + 64);
    for block in 1u32.. {
        let mut m = key.clone();
        m.update(salt);
        m.update(&block.to_be_bytes());
        let mut u = m.finalize().into_bytes();
        let mut t = u;
        for _ in 1..rounds {
            let mut m = key.clone();
            m.update(&u);
            u = m.finalize().into_bytes();
            t.iter_mut().zip(&u).for_each(|(a, b)| *a ^= b);
        }
        out.extend_from_slice(&t);
        if out.len() >= len {
            break;
        }
    }
    out.truncate(len);
    out
}

fn bplist(v: &Value) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    v.to_writer_binary(&mut out)?;
    Ok(out)
}

fn dict<const N: usize>(kv: [(&str, Value); N]) -> Value {
    Value::Dictionary(kv.into_iter().map(|(k, v)| (k.to_string(), v)).collect::<Dictionary>())
}

/// Writes the login account into `dir`: the name, the PBKDF2 blob loginwindow checks the password against and, only
/// for test machines, the autologin `kcpassword`. The salt is kept, so the same password gives the same blob and the
/// returned stamp only changes when the account does. The password itself is not written anywhere.
pub fn credentials(dir: &Path, user: &str, full_name: &str, password: &str, autologin: bool) -> Result<String> {
    let ok = user.starts_with(|c: char| c.is_ascii_alphabetic()) && user.len() <= 31 && user.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    ensure!(ok, "the user name must be ascii letters, digits or _, starting with a letter");
    // Apple's own accounts and /Users/Shared: the volume ignores case, so writing it would fail at the very end
    ensure!(!["root", "daemon", "nobody", "shared"].contains(&user.to_ascii_lowercase().as_str()), "macOS keeps the user name {user} for itself");
    ensure!(password.chars().count() >= 4 && !password.chars().any(char::is_control), "the password must be at least 4 characters");
    ensure!(full_name.chars().count() <= 80 && !full_name.chars().any(char::is_control), "the full name must be one line of at most 80 characters");
    fs::create_dir_all(dir)?;
    let salt = match fs::read(dir.join("salt")) {
        Ok(s) if s.len() == 32 => s,
        _ => {
            let s = random::<32>()?.to_vec();
            fs::write(dir.join("salt"), &s)?;
            s
        }
    };
    let shadow = dict([(
        "SALTED-SHA512-PBKDF2",
        dict([
            ("entropy", Value::Data(pbkdf2_sha512(password.as_bytes(), &salt, ITERATIONS, 128))),
            ("iterations", Value::Integer((ITERATIONS as u64).into())),
            ("salt", Value::Data(salt)),
        ]),
    )]);
    let blob = base64(&bplist(&shadow)?);
    fs::write(dir.join("user"), format!("{user}\n"))?;
    // the name the login window shows; without one it is the account name, as before
    let full = dir.join("fullname");
    if full_name.trim().is_empty() {
        let _ = fs::remove_file(&full);
    } else {
        fs::write(&full, format!("{}\n", full_name.trim()))?;
    }
    fs::write(dir.join("shd.b64"), &blob)?;
    let kc = dir.join("kcpassword");
    let _ = fs::remove_file(&kc);
    if autologin {
        let mut o = OpenOptions::new();
        o.write(true).create(true).truncate(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
        o.open(&kc)?.write_all(&kcpassword(password.as_bytes()))?;
    }
    // the stamp of an account without a full name is what it was before there were full names
    let named = if full_name.trim().is_empty() { String::new() } else { format!(" {}", full_name.trim()) };
    let digest = Sha256::digest(format!("{user} {autologin} {blob}{named}"));
    Ok(digest.iter().take(8).map(|b| format!("{b:02x}")).collect())
}

fn base64(d: &[u8]) -> String {
    const T: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut s = String::new();
    for c in d.chunks(3) {
        let n = c.iter().enumerate().fold(0u32, |n, (i, &b)| n | (b as u32) << (16 - 8 * i));
        for i in 0..4 {
            s.push(if i <= c.len() { T[(n >> (18 - 6 * i)) as usize & 63] as char } else { '=' });
        }
    }
    s
}

/// Keeps the keyboard layout chosen in the installer (its id, "de") beside the account for root-apply, and returns what
/// it adds to the stamp of the root step. A layout nobody mapped is no reason to stop: macOS then starts with U.S.
pub fn keyboard(dir: &Path, id: Option<&str>) -> Result<String> {
    let file = dir.join("keyboard");
    match id.filter(|i| anathema_rootapply::mac_layout(i).is_some()) {
        Some(id) => {
            fs::write(&file, format!("{id}\n"))?;
            Ok(format!(" keyboard {id}"))
        }
        None => {
            if let Some(id) = id {
                ev::log(format!("no macOS keyboard layout is known for {id:?}: macOS starts with U.S."));
            }
            let _ = fs::remove_file(&file);
            Ok(String::new())
        }
    }
}

/// Keeps the time zone ("Europe/Berlin"), country ("DE") and language ("de") chosen in the installer beside the
/// account for root-apply, and returns what they add to the stamp of the root step. A value nobody knows is logged and
/// left out: it is no reason to stop.
pub fn region(dir: &Path, zone: Option<&str>, country: Option<&str>, language: Option<&str>) -> Result<String> {
    use anathema_rootapply::region::{is_country, is_language, is_zone};
    let file = dir.join("region");
    let known = |what: &str, v: Option<&str>, ok: fn(&str) -> bool| match v {
        Some(v) if ok(v) => v.to_string(),
        Some(v) => {
            ev::log(format!("unknown {what} {v:?}: left out"));
            String::new()
        }
        None => String::new(),
    };
    let lines = [known("time zone", zone, is_zone), known("region", country, is_country), known("language", language, is_language)];
    if lines.iter().all(String::is_empty) {
        let _ = fs::remove_file(&file);
        return Ok(String::new());
    }
    fs::write(&file, format!("{}\n", lines.join("\n")))?;
    Ok(format!(" region {}", lines.join(",")))
}

/// A still picture through the wallpaper image extension: no GPU for aerials (gen_wallpaper_index.py).
/// And Apple's "Hello" as the screen saver: an image is none, so without a choice of its own the idle screen falls back
/// to Apple's video, which decodes on the processor for as long as nobody is there. This is what a new account starts
/// with, in the shape System Settings writes; the person's next choice there replaces it.
fn wallpaper_index() -> Result<Vec<u8>> {
    const PICTURE: &str = "file:///System/Library/Wallpapers/.default/DefaultAerial.jpg";
    const SAVER: &str = "file:///System/Library/ExtensionKit/Extensions/Hello.appex";
    let s = |v: &str| Value::String(v.into());
    let color = Value::Array([0.2549019607843137, 0.4117647058823529, 0.6666666666666666, 1.0].map(Value::Real).to_vec());
    let image = bplist(&dict([
        ("placement", Value::Integer(4u64.into())),
        ("backgroundColor", dict([("components", color), ("colorSpace", Value::Data(bplist(&s("kCGColorSpaceGenericRGB"))?))])),
    ]))?;
    let saver = bplist(&dict([("module", dict([("relative", s(SAVER))]))]))?;
    let options = bplist(&dict([("values", dict([("placement", dict([("picker", dict([("_0", dict([("id", s("FillScreen"))]))]))]))]))]))?;
    // 2026-12-06 22:00 UTC
    let when = Value::Date((std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_796_594_400)).into());
    let choice = |provider: &str, config: Vec<u8>, files: Vec<Value>| {
        let choice = dict([("Configuration", Value::Data(config)), ("Files", Value::Array(files)), ("Provider", s(provider))]);
        dict([
            (
                "Content",
                dict([
                    ("Choices", Value::Array(vec![choice])),
                    ("EncodedOptionValues", Value::Data(options.clone())),
                    ("Shuffle", s("$null")),
                ]),
            ),
            ("LastSet", when.clone()),
            ("LastUse", when.clone()),
        ])
    };
    let content = dict([
        ("Desktop", choice("com.apple.wallpaper.extension.image", image, vec![dict([("relative", s(PICTURE))])])),
        ("Idle", choice("com.apple.wallpaper.choice.screen-saver", saver, vec![])),
        ("Type", s("individual")),
    ]);
    bplist(&dict([("AllSpacesAndDisplays", content.clone()), ("Displays", dict([])), ("Spaces", dict([])), ("SystemDefault", content)]))
}

/// The engine's boot marker (tools m27_apply BOOTMARK): one console line once launchd runs jobs, saying whether the
/// root volume is writable and which serial ttys there are.
const BOOTMARK: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\">\n<dict>\n\t<key>Label</key>\n\t<string>com.anathema.bootmark</string>\n\t<key>ProgramArguments</key>\n\t<array>\n\t\t<string>/bin/sh</string>\n\t\t<string>-c</string>\n\t\t<string>b=$(/usr/sbin/sysctl -n kern.boottime | /usr/bin/sed 's/^{ sec = \\([0-9]*\\).*/\\1/'); n=$(/bin/date +%s); w=no; /usr/bin/touch /private/var/db/.anathema-rw 2&gt;/dev/null &amp;&amp; w=yes; echo \"anathema-booted: $((n-b))s after kernel start, root rw ${w}, ttys: $(/bin/ls /dev/cu.* 2&gt;/dev/null | /usr/bin/tr '\\n' ' ')\" &gt; /dev/console</string>\n\t</array>\n\t<key>RunAtLoad</key>\n\t<true/>\n</dict>\n</plist>\n";

/// nocry-adbd on the VirtIO console Anthem names `adb` and on port 5555, restarted when it exits.
const ADBD_PLIST: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\">\n<dict>\n\t<key>Label</key>\n\t<string>com.anathema.nocry-adbd</string>\n\t<key>ProgramArguments</key>\n\t<array>\n\t\t<string>/usr/local/sbin/nocry-adbd</string>\n\t\t<string>--tty</string>\n\t\t<string>/dev/cu.adb</string>\n\t\t<string>--tcp</string>\n\t\t<string>0.0.0.0:5555</string>\n\t</array>\n\t<key>RunAtLoad</key>\n\t<true/>\n\t<key>KeepAlive</key>\n\t<true/>\n\t<key>StandardErrorPath</key>\n\t<string>/private/var/log/nocry-adbd.log</string>\n</dict>\n</plist>\n";

/// `--test-vm`: what root-apply installs for a test machine (see rootapply's "test vm").
pub fn test_vm(out: &Path, adbd: &Path) -> Result<()> {
    let vm = out.join("vm");
    fs::create_dir_all(&vm)?;
    fs::copy(adbd, vm.join("nocry-adbd")).with_context(|| format!("copying {}", adbd.display()))?;
    fs::write(vm.join("com.anathema.bootmark.plist"), BOOTMARK)?;
    fs::write(vm.join("com.anathema.nocry-adbd.plist"), ADBD_PLIST)?;
    Ok(())
}

/// The Metal layer every system ships when the assets have it: the Vulkan package (tools/m27/virtio3d/build-vulkan.sh's
/// tarball: Venus, lavapipe, the Khronos loader, /Library/Anathema/Vulkan and the loader's manifests in
/// /usr/local/share/vulkan) and the Metal bundle (tools/m27/metal/build-macos.sh). With a hardware Vulkan device the
/// gate gives processes Metal; on a CPU device or none it turns Metal and the display pipes off for the boot.
pub const GPU_VULKAN: &str = "anathema-vulkan-macos-x86_64.tar.gz";
pub const GPU_METAL: &str = "AnathemaMetal.bundle";
/// fix40's site (CoreDisplay::UseIOPresentment, 26C62): `--gpu` leaves its own code there
const FIX40_AT: u64 = 127225696;
/// The CoreDisplay vendor byte (26C62, at 128084084): CoreDisplay classifies each framebuffer by its class name and
/// keeps IOPresentment off when none is Intel, AMD, NVIDIA or Apple's paravirtual one. The byte is the constant its
/// classifier answers for "none of them" (1, unknown); 2 makes that the integrated-GPU answer, so IOPresentment and
/// display-pipe info follow CoreDisplay's preferences for an integrated GPU, without naming our classes after a GPU
/// maker. Patched with the bytes around it, which are unique in the file.
const VENDOR: Patch = patch!(
    "",
    128084076,
    [0x48, 0x83, 0xf8, 0xff, 0x0f, 0x94, 0xc0, 0xb9, 0x01, 0x00, 0x00, 0x00, 0x41, 0xbf, 0x08, 0x00, 0x00, 0x00, 0x44, 0x0f, 0x44, 0xf9],
    [0x48, 0x83, 0xf8, 0xff, 0x0f, 0x94, 0xc0, 0xb9, 0x02, 0x00, 0x00, 0x00, 0x41, 0xbf, 0x08, 0x00, 0x00, 0x00, 0x44, 0x0f, 0x44, 0xf9],
    "gpu CoreDisplay vendor of an unknown framebuffer: integrated"
);

/// Whether the assets hold the Metal layer (both parts); a build without it still works, without Metal.
pub fn has_metal_layer(assets: &Path) -> bool {
    assets.join(GPU_VULKAN).is_file() && assets.join(GPU_METAL).join("Contents/Info.plist").is_file()
}

/// For root-apply: the Vulkan package, unpacked from its gzip into gpu/vulkan.tar, and the Metal bundle
/// (gpu/AnathemaMetal.bundle).
pub fn metal_layer(out: &Path, assets: &Path) -> Result<()> {
    let g = out.join("gpu");
    let _ = fs::remove_dir_all(&g);
    fs::create_dir_all(&g)?;
    let gz = fs::File::open(assets.join(GPU_VULKAN)).with_context(|| format!("assets/{GPU_VULKAN}"))?;
    let mut tar = fs::File::create(g.join("vulkan.tar"))?;
    std::io::copy(&mut flate2::read::GzDecoder::new(gz), &mut tar).with_context(|| format!("unpacking assets/{GPU_VULKAN}"))?;
    copy_dir(&assets.join(GPU_METAL), &g.join(GPU_METAL))?;
    Ok(())
}

/// `--gpu`: the mark (gpu/iop) that has root-apply leave fix39 out. The main cache's part is in `make`.
pub fn gpu(out: &Path) -> Result<()> {
    fs::create_dir_all(out.join("gpu"))?;
    fs::write(out.join("gpu/iop"), "")?;
    Ok(())
}

fn copy_dir(from: &Path, to: &Path) -> Result<()> {
    fs::create_dir_all(to)?;
    for e in fs::read_dir(from).with_context(|| format!("reading {}", from.display()))? {
        let e = e?;
        let dst = to.join(e.file_name());
        if e.file_type()?.is_dir() {
            copy_dir(&e.path(), &dst)?;
        } else {
            fs::copy(e.path(), &dst).with_context(|| format!("copying {}", e.path().display()))?;
        }
    }
    Ok(())
}

/// The parts of the kernel collection (kc::parts), for the installed system's Library/Anathema/Drivers/parts.
pub fn collection_parts(out: &Path, parts: &Path) -> Result<()> {
    let to = out.join("drivers");
    fs::create_dir_all(&to)?;
    for f in [anathema_kc::parts::ARCHIVE, anathema_kc::parts::RECORD] {
        fs::copy(parts.join(f), to.join(f)).with_context(|| format!("the parts of the kernel collection lack {f}"))?;
    }
    Ok(())
}

/// `app` is the on-stick disk installer (assets/M27Installer.app) and `companion` the companion app
/// (assets/Anathema.app), built from commit `build`. `app` is None for a volume written straight to its disk
/// (`build --installed`), which gets no disk installer.
/// `describe_caches`: the dyld caches go in as descriptions over the stock files in `inputs` (see [`cache_described`]);
/// only for a root put together in memory, while `inputs` stays where it is until the volume is written.
/// `gpu`: the main cache for the GPU display path (see `patches`). Changes Apple's signed code, as the other patches do.
#[allow(clippy::too_many_arguments)]
pub fn make(inputs: &Path, aot_dir: &Path, out: &Path, account: &Path, app: Option<&Path>, companion: &Path, build: &str, describe_caches: bool, gpu: bool) -> Result<()> {
    let _ = fs::remove_dir_all(out);
    fs::create_dir_all(out)?;
    fs::create_dir_all(out.join("creds"))?;
    for name in ["user", "fullname", "keyboard", "region", "shd.b64", "kcpassword"] {
        if account.join(name).exists() {
            fs::copy(account.join(name), out.join("creds").join(name))?;
        }
    }
    // before anything read from Apple's files: the test runs `make` this far without them
    if let Some(app) = app {
        copy_dir(app, &out.join("installer/M27Installer.app"))?;
    }
    let bundle = out.join("companion/Anathema.app");
    copy_dir(companion, &bundle)?;
    // the programs come translated, through aot/list.tsv, and the arm64 signature no longer describes them
    for d in ["Contents/MacOS", "Contents/_CodeSignature"] {
        let _ = fs::remove_dir_all(bundle.join(d));
    }
    fs::write(out.join("companion/build"), build)?;
    // by the entry list, so a blob store works too; symlinks are followed inside the cryptex
    let rosetta = crate::inputs::Part::load(inputs, "cryptex-rosetta")?;
    if gpu {
        ev::log("--gpu: IOPresentment left on, CoreDisplay vendor byte patch (the shared cache is signed again ad hoc)");
    }
    for rel in caches() {
        ev::log(format!("dyld cache: {rel}"));
        let src = rosetta.file(&rel).with_context(|| format!("{rel} is not in the Rosetta cryptex"))?;
        if describe_caches {
            cache_described(&src, &out.join("cache").join(&rel), &rel, &patches(&rel, gpu))?;
        } else {
            cache(&src, &out.join("cache").join(&rel), &rel, &patches(&rel, gpu))?;
        }
    }
    // root-apply reads aot/list.tsv and the files it names; MenuBarAgent.app is already in the root
    let aot = out.join("aot");
    fs::create_dir_all(&aot)?;
    let list = fs::read_to_string(aot_dir.join("list.tsv"))?;
    for line in list.lines() {
        let (_, file) = line.split_once('\t').context("list.tsv line without a tab")?;
        let (from, to) = (aot_dir.join(file), aot.join(file));
        if fs::hard_link(&from, &to).is_err() {
            fs::copy(&from, &to).with_context(|| format!("copying {}", from.display()))?;
        }
    }
    fs::write(aot.join("list.tsv"), list)?;
    fs::write(out.join("Index.plist"), wallpaper_index()?)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    /// libsystem_sandbox stays Apple's: its entry points answered 0 without doing anything (fix273m), so a daemon that
    /// enters its own sandbox ran without one and was told it had it.
    #[test]
    fn the_sandbox_entry_points_are_not_patched() {
        const LIBSYSTEM_SANDBOX: std::ops::Range<u64> = 0x152E_0000..0x152E_7816; // its __TEXT in 26C62's cache
        for p in super::PATCHES.iter().filter(|p| p.file.is_empty()) {
            assert!(!LIBSYSTEM_SANDBOX.contains(&p.at), "{} is in libsystem_sandbox", p.what);
        }
    }

    /// The Metal layer goes into the payload only when the assets have both parts: the package as an uncompressed tar
    /// for root-apply and the bundle as it is; no gpu/iop without --gpu.
    #[test]
    fn metal_layer_from_the_assets() {
        use std::io::Write;
        let d = std::env::temp_dir().join(format!("anathema-metal-layer-{}", std::process::id()));
        let (assets, out) = (d.join("assets"), d.join("pay"));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(assets.join("AnathemaMetal.bundle/Contents/MacOS")).unwrap();
        assert!(!super::has_metal_layer(&assets));
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        gz.write_all(b"tar bytes").unwrap();
        fs::write(assets.join(super::GPU_VULKAN), gz.finish().unwrap()).unwrap();
        assert!(!super::has_metal_layer(&assets), "a bundle without Info.plist counted");
        fs::write(assets.join("AnathemaMetal.bundle/Contents/Info.plist"), b"info").unwrap();
        fs::write(assets.join("AnathemaMetal.bundle/Contents/MacOS/AnathemaMetal"), b"gate").unwrap();
        assert!(super::has_metal_layer(&assets));
        super::metal_layer(&out, &assets).unwrap();
        assert_eq!(fs::read(out.join("gpu/vulkan.tar")).unwrap(), b"tar bytes");
        assert_eq!(fs::read(out.join("gpu/AnathemaMetal.bundle/Contents/MacOS/AnathemaMetal")).unwrap(), b"gate");
        assert!(!out.join("gpu/iop").exists());
        let _ = fs::remove_dir_all(&d);
    }

    /// `--gpu` leaves CoreDisplay's own code at fix40's site and sets the vendor byte 1 -> 2; every other patch stays,
    /// and the other cache files get the same patches either way.
    #[test]
    fn gpu_patches_leave_fix40_out_and_set_the_vendor_byte() {
        let at = |rel: &str, gpu| super::patches(rel, gpu).iter().map(|p| p.at).collect::<Vec<_>>();
        let (plain, gpu) = (at(super::MAIN, false), at(super::MAIN, true));
        assert!(plain.contains(&super::FIX40_AT) && !plain.contains(&super::VENDOR.at));
        let mut want: Vec<u64> = plain.iter().copied().filter(|a| *a != super::FIX40_AT).collect();
        want.push(super::VENDOR.at);
        assert_eq!(gpu, want);
        for rel in super::caches().iter().filter(|r| *r != super::MAIN) {
            assert_eq!(at(rel, false), at(rel, true), "{rel}");
        }
        let changed: Vec<_> = super::VENDOR.old.iter().zip(super::VENDOR.new).enumerate().filter(|(_, (o, n))| o != n).collect();
        assert_eq!(super::VENDOR.old.len(), super::VENDOR.new.len());
        assert_eq!(changed, [(8, (&1, &2))]);
    }

    #[test]
    fn no_autologin_unless_asked() {
        let d = std::env::temp_dir().join(format!("anathema-creds-{}", std::process::id()));
        let a = super::credentials(&d, "alice", "", "correct horse", false).unwrap();
        assert!(!d.join("kcpassword").exists());
        assert_eq!(super::credentials(&d, "alice", "", "correct horse", false).unwrap(), a);
        assert_ne!(super::credentials(&d, "alice", "", "other pass", false).unwrap(), a);
        super::credentials(&d, "alice", "", "correct horse", true).unwrap();
        assert!(d.join("kcpassword").exists());
        super::credentials(&d, "alice", "", "correct horse", false).unwrap();
        assert!(!d.join("kcpassword").exists());
        assert!(super::credentials(&d, "alice", "", "abc", false).is_err());
        for name in ["root", "Root", "DAEMON", "nobody", "shared", "Shared"] {
            assert!(super::credentials(&d, name, "", "correct horse", false).is_err(), "{name}");
        }
        assert!(super::credentials(&d, "shared1", "", "correct horse", false).is_ok());
        // a full name is kept beside the account name and changes the stamp; taking it away removes it again
        let named = super::credentials(&d, "alice", "Alice Liddell", "correct horse", false).unwrap();
        assert_ne!(named, a);
        assert_eq!(fs::read_to_string(d.join("fullname")).unwrap(), "Alice Liddell\n");
        assert_eq!(super::credentials(&d, "alice", "", "correct horse", false).unwrap(), a);
        assert!(!d.join("fullname").exists());
        assert!(super::credentials(&d, "alice", "two\nlines", "correct horse", false).is_err());
        // names are counted in characters, not bytes: 80 two-byte letters pass, 81 do not; nothing is cut or changed
        for name in ["Zoë O’Brien-Núñez", "D'Arcy O'Neil", "李小龍", &"é".repeat(80)] {
            super::credentials(&d, "alice", name, "correct horse", false).unwrap();
            assert_eq!(fs::read_to_string(d.join("fullname")).unwrap(), format!("{name}\n"));
        }
        assert!(super::credentials(&d, "alice", &"é".repeat(81), "correct horse", false).is_err());
        // spaces around the name are not part of it
        super::credentials(&d, "alice", "  Ada Lovelace ", "correct horse", false).unwrap();
        assert_eq!(fs::read_to_string(d.join("fullname")).unwrap(), "Ada Lovelace\n");
        let _ = std::fs::remove_dir_all(&d);
    }

    use super::*;

    /// This list and the one of the image builders' pipeline (gen_cache.py) patch the same cache. fix273pk was in that one
    /// only, and every app extension died on installed systems. Places differ in kind (a file offset here, a function
    /// there), so the names and the bytes are compared.
    #[test]
    fn the_cache_patches_are_those_of_gen_cache_py() {
        let py = include_str!("../../../tools/m27/r273/pipeline/gen_cache.py");
        let list = py.split_once("\nPATCHES = [").unwrap().1.split_once("\n]").unwrap().0;
        let code: String = list.lines().filter(|l| !l.trim_start().starts_with('#')).collect::<Vec<_>>().join("\n");
        let quoted: Vec<&str> = code.split('\'').skip(1).step_by(2).collect();
        let name = |what: &str| what.split(' ').next().unwrap().to_string();
        let mut theirs: Vec<(String, String, String)> = (2..quoted.len()).filter(|&i| quoted[i].starts_with("fix")).map(|i| (name(quoted[i]), quoted[i - 2].into(), quoted[i - 1].into())).collect();
        assert!(theirs.len() >= 14 && py.contains("what = 'unwind273 "), "gen_cache.py is written differently now");
        let hex = |b: &[u8]| b.iter().map(|x| format!("{x:02x}")).collect::<String>();
        // gen_cache.py works unwind273's bytes out from the cache, and has opencl273's text outside the list; fix273rf comes
        // from sysfolders.py, see the_system_folders_code_is_reached, and fix273ci from cisoft.py, see the test after it
        let mut ours: Vec<(String, String, String)> = PATCHES.iter().filter(|p| !["unwind273", "opencl273", "fix273rf", "fix273ci"].contains(&&*name(p.what))).map(|p| (name(p.what), p.old_sha256.map_or(hex(p.old), |h| format!("sha256{}:{h}", if p.must_fit { "!" } else { "" })), hex(p.new))).collect();
        assert_eq!(ours.len() + 6, PATCHES.len());
        assert!(py.contains(" + sysfolders.sites(cache) + cisoft.sites(cache):"));
        let cl = PATCHES.iter().find(|p| name(p.what) == "opencl273").unwrap();
        let text = |b: &[u8]| std::str::from_utf8(b).unwrap().trim_matches('\0').to_string();
        assert!(py.contains(&format!("ENGINE = b'\\0{}\\0'", text(cl.old))) && py.contains("new = ENGINE.replace(b'libcld', b'libxld')"));
        assert_eq!(text(cl.new), text(cl.old).replace("libcld", "libxld"));
        // Mac Catalyst programs still get the engine, by a library with the new name in their own folder: without Metal they
        // have no other renderer in Core Image, and Maps ended within a minute
        let lib = include_bytes!("../../../tools/m27/r273/pipeline/guest/libxldcpuengine.dylib");
        for path in [format!("/System/iOSSupport{}\0", text(cl.new)), format!("{}\0", text(cl.old))] {
            assert!(lib.windows(path.len()).any(|w| w == path.as_bytes()), "{path}");
        }
        theirs.sort();
        ours.sort();
        assert_eq!(ours, theirs);
        assert!(PATCHES.iter().all(|p| p.old.len() <= p.new.len() && p.old.is_empty() == p.old_sha256.is_some()));
    }

    /// Core Image's call leads to the first byte of our code, which goes on to the function that was called before, or back
    /// into -[CIContext initWithOptions:]. test_cisoft.py runs the code.
    #[test]
    fn the_window_server_code_is_reached() {
        let p: Vec<&Patch> = PATCHES.iter().filter(|p| p.what.starts_with("fix273ci ")).collect();
        let [code, call] = p[..] else { panic!("{} patches", p.len()) };
        let to = |at: u64, b: &[u8]| at as i64 + b.len() as i64 + i64::from(i32::from_le_bytes(b[b.len() - 4..].try_into().unwrap()));
        assert_eq!((call.old[0], call.new[0], &call.old[5..]), (0xe8, 0xe8, &call.new[5..]));
        assert_eq!(to(call.at, &call.new[..5]), code.at as i64);
        let jne = code.new.windows(2).position(|w| w == [0x0f, 0x85]).unwrap();
        assert_eq!(to(code.at + jne as u64, &code.new[jne..jne + 6]), to(call.at, &call.old[..5]));
        let name = b"/System/Library/PrivateFrameworks/SkyLight.framework/Resources/WindowServer\0";
        assert!(code.new.ends_with(name));
        let jmp = code.new.len() - name.len() - 5;
        assert_eq!((code.new[jmp], to(code.at + jmp as u64, &code.new[jmp..jmp + 5])), (0xe9, call.at as i64 - 0xc0 + 0x7f));
        assert!(code.must_fit && code.old.len() == code.new.len() && code.old.iter().all(|b| *b == 0));
    }

    /// Security's stub of statfs leads to the first byte of our code, whose last six bytes are that stub again: a jump
    /// through the same slot. test_sysfolders.py runs the code and compares it with its source.
    #[test]
    fn the_system_folders_code_is_reached() {
        let p: Vec<&Patch> = PATCHES.iter().filter(|p| p.what.starts_with("fix273rf ")).collect();
        let [code, stub] = p[..] else { panic!("{} patches", p.len()) };
        let to = |at: u64, b: &[u8]| at as i64 + b.len() as i64 + i64::from(i32::from_le_bytes(b[b.len() - 4..].try_into().unwrap()));
        assert_eq!((stub.new[0], stub.new[5]), (0xe9, 0x90));
        assert_eq!(to(stub.at, &stub.new[..5]), code.at as i64);
        let moved = code.new.len() - 6;
        assert_eq!((&stub.old[..2], &code.new[moved..moved + 2]), (&[0xff, 0x25][..], &[0xff, 0x25][..]));
        assert_eq!(to(code.at + moved as u64, &code.new[moved..]), to(stub.at, stub.old));
        // only zeros are written over, and the stub isn't changed where the code isn't there
        assert!(code.must_fit && code.old.len() == code.new.len() && code.old.iter().all(|b| *b == 0));
    }

    /// The bytes of the icon mask patch: the one call in them goes to CGContextGetCTM's stub,
    /// and the number the scale is held above is (1/4) squared, read from where it lies.
    #[test]
    fn the_icon_mask_patch_calls_and_reads_the_right_places() {
        const VA: i64 = 0x7ff8_0000_0000; // the cache's first file: address minus file offset
        const GET_CTM: i64 = 0x7ff8_1a5f_b518;
        let p = PATCHES.iter().find(|p| p.what.starts_with("fix273im ")).unwrap();
        assert_eq!((p.file, p.at, p.new.len()), ("", 0x1a4d_7d3c, 59));
        assert_eq!(p.at / 4096, (p.at + 58) / 4096, "one page");
        assert!(p.old.is_empty() && p.old_sha256.is_some_and(|h| h.len() == 64), "the old bytes are known by their hash");
        assert!(!p.wanted(p.new, "", 0).unwrap() && !p.wanted(&[0; 59], "", 0).unwrap(), "in place already, or other code: nothing is written");
        let int = |i: usize| i32::from_le_bytes(p.new[i..i + 4].try_into().unwrap());
        assert_eq!(p.new[10], 0xe8);
        assert_eq!(VA + p.at as i64 + 15 + i64::from(int(11)), GET_CTM);
        let max = p.new.windows(4).position(|w| w == [0xf3, 0x0f, 0x5f, 0x05]).unwrap() + 4;
        let number = (max as i32 + 4 + int(max)) as usize;
        assert_eq!((p.new[number - 1], f32::from_le_bytes(p.new[number..number + 4].try_into().unwrap())), (0xb9, 0.0625));
    }

    /// The empty OpenGL surface patch: one page, in every build of the cache, never left out silently, and both its ways on
    /// go where Apple's code goes on. test_empty_gl.py runs the bytes.
    #[test]
    fn the_empty_gl_surface_patch_must_fit() {
        const SKYLIGHT: u64 = 95102949 - 0x897e5; // where the library lies in the file
        for gpu in [false, true] {
            assert_eq!(super::patches(super::MAIN, gpu).iter().filter(|p| p.what.starts_with("fix273gl ")).count(), 1);
        }
        let p = super::PATCHES.iter().find(|p| p.what.starts_with("fix273gl ")).unwrap();
        assert_eq!((p.file, p.new.len(), p.must_fit), ("", 82, true));
        assert_eq!(p.at / 4096, (p.at + 81) / 4096, "one page");
        assert!(!p.wanted(p.new, "", 0).unwrap(), "in place already");
        assert!(p.wanted(&[0; 82], "cache", 7).unwrap_err().to_string().starts_with("cache+7: other code than expected (fix273gl "));
        let goes_to = |jump: usize| p.at - SKYLIGHT + jump as u64 + 2 + u64::from(p.new[jump + 1]);
        assert_eq!((p.new[38], goes_to(38)), (0x75, 0x89859), "an update is running");
        assert_eq!((p.new[50], goes_to(50)), (0xeb, 0x89837), "one has to begin");
    }

    #[test]
    fn every_layout_the_installer_offers_has_one_in_macos() {
        let offered: Vec<&str> = include_str!("../../../tools/m27/gui/installer/assets/keymaps/keymaps.txt").lines().filter_map(|l| l.strip_prefix('@')?.split('\t').next()).collect();
        assert!(offered.len() > 60);
        for id in offered {
            assert!(anathema_rootapply::mac_layout(id).is_some(), "{id}");
        }
        assert_eq!(anathema_rootapply::mac_layout("us"), Some(("US", "U.S.", 0)));
        for id in ["", "#", "xx"] {
            assert_eq!(anathema_rootapply::mac_layout(id), None);
        }
    }

    /// Only the chosen layout is enabled in macOS, so it has to type the Latin letters a password may hold. The
    /// installer offers no Cyrillic, Greek, Arabic or other such layout (make-keymaps.py leaves them out); one that is
    /// added needs U.S. enabled beside it and the input menu at the login window.
    #[test]
    fn every_layout_the_installer_offers_types_latin_letters() {
        let (mut id, mut letters) = ("", std::collections::BTreeMap::<&str, String>::new());
        for l in include_str!("../../../tools/m27/gui/installer/assets/keymaps/keymaps.txt").lines() {
            if let Some(head) = l.strip_prefix('@') {
                id = head.split('\t').next().unwrap();
                letters.insert(id, String::new());
            } else if let Some(c) = l.split(' ').nth(1).filter(|_| l.starts_with(|c: char| c.is_ascii_digit())).and_then(|v| char::from_u32(u32::from_str_radix(v, 16).ok()?)) {
                letters.get_mut(id).unwrap().push(c);
            }
        }
        for (id, has) in &letters {
            let missing: String = ('a'..='z').filter(|c| !has.contains(*c)).collect();
            // these two have no such keys, in the installer and in macOS alike
            let known = match *id {
                "az" => "w",
                "tm" => "cqvx",
                _ => "",
            };
            assert_eq!(missing, known, "{id}");
        }
        for id in ["us", "de", "fr", "tr", "lt"] {
            assert!(letters.contains_key(id), "{id}");
        }
        for id in ["ru", "ua", "gr", "ara", "il", "bg", "rs", "th"] {
            assert!(!letters.contains_key(id), "{id} is offered now: enable U.S. beside it");
        }
    }

    #[test]
    fn an_unknown_layout_does_not_stop_the_build_or_leave_an_old_one() {
        let d = std::env::temp_dir().join(format!("anathema-keyboard-{}", std::process::id()));
        fs::create_dir_all(&d).unwrap();
        assert_eq!(keyboard(&d, Some("fr")).unwrap(), " keyboard fr");
        assert_eq!(fs::read_to_string(d.join("keyboard")).unwrap(), "fr\n");
        for id in [Some("xx"), None] {
            assert_eq!(keyboard(&d, id).unwrap(), "");
            assert!(!d.join("keyboard").exists());
        }
        let _ = fs::remove_dir_all(&d);
    }

    /// `build --password-stdin --user NAME` as far as it can run without Apple's packages: the account the build
    /// writes (creds/user, creds/shd.b64) is copied into the payload like `make` does, and root-apply puts the hash
    /// into the user record. Only `--test-autologin` (a kcpassword) turns autologin on; otherwise nothing logs in.
    #[test]
    fn the_password_reaches_the_user_record_and_only_tests_autologin() {
        let work = std::env::temp_dir().join(format!("anathema-creds-chain-{}", std::process::id()));
        let _ = fs::remove_dir_all(&work);
        let ll = "Library/Preferences/com.apple.loginwindow.plist";
        for autologin in [false, true] {
            let (account, pay, tree) = (work.join(format!("account-{autologin}")), work.join(format!("pay-{autologin}")), work.join(format!("tree-{autologin}")));
            // one of the two accounts has a full name: it must reach the record the login window reads
            // with an accent, an apostrophe and a letter outside Latin-1, which the record must keep as they are
            let full = if autologin { "" } else { "Zoë O’Brien-Núñez Šimić" };
            credentials(&account, "mallory", full, "correct horse", autologin).unwrap();
            assert_eq!(fs::read_to_string(account.join("user")).unwrap(), "mallory\n");
            assert!(!fs::read_to_string(account.join("shd.b64")).unwrap().is_empty());
            assert_eq!(account.join("kcpassword").exists(), autologin);
            // and one has a keyboard layout: it must reach the file the login window reads
            let layout = (!autologin).then_some("de");
            assert_eq!(keyboard(&account, layout).unwrap(), if autologin { "" } else { " keyboard de" });
            // and a time zone, a region and a language: they must reach the files macOS reads
            if !autologin {
                assert_eq!(region(&account, Some("Europe/Berlin"), Some("DE"), Some("de")).unwrap(), " region Europe/Berlin,DE,de");
            } else {
                assert_eq!(region(&account, None, None, None).unwrap(), "");
            }

            // `make` copies the account and the two apps, then stops for want of Apple's files; the rest of the
            // payload root-apply reads is made up here
            let app = work.join("M27Installer.app");
            fs::create_dir_all(app.join("Contents/MacOS")).unwrap();
            fs::write(app.join("Contents/MacOS/M27Installer"), b"program").unwrap();
            fs::write(app.join("Contents/Info.plist"), b"info").unwrap();
            let companion = work.join("Anathema.app");
            for (f, text) in [("Contents/MacOS/Anathema", "arm64"), ("Contents/_CodeSignature/CodeResources", "arm64"), ("Contents/Info.plist", "info")] {
                fs::create_dir_all(companion.join(f).parent().unwrap()).unwrap();
                fs::write(companion.join(f), text).unwrap();
            }
            assert!(make(&work.join("no-inputs"), &work, &pay, &account, Some(&app), &companion, "0123abcd", false, false).is_err());
            assert!(!pay.join("companion/Anathema.app/Contents/MacOS").exists());
            fs::create_dir_all(pay.join("aot/MenuBarAgent.app/Contents")).unwrap();
            fs::write(pay.join("aot/MenuBarAgent.app/Contents/Info.plist"), b"info").unwrap();
            let mut list = String::new();
            for name in crate::build::COMPANION_PROGRAMS {
                list += &format!("Applications/Anathema.app/Contents/MacOS/{name}\t{name}.x86\n");
                fs::write(pay.join(format!("aot/{name}.x86")), b"x86").unwrap();
            }
            fs::write(pay.join("aot/list.tsv"), list).unwrap();
            fs::write(pay.join("Index.plist"), b"idx").unwrap();
            // a tree an earlier test build left behind
            fs::create_dir_all(tree.join("Library/Preferences")).unwrap();
            let mut stale = Dictionary::new();
            stale.insert("autoLoginUser".into(), Value::String("old".into()));
            stale.insert("autoLoginUserScreenLocked".into(), Value::Boolean(false));
            Value::Dictionary(stale).to_file_binary(tree.join(ll)).unwrap();
            fs::create_dir_all(tree.join("private/etc")).unwrap();
            fs::write(tree.join("private/etc/kcpassword"), b"stale").unwrap();

            let manifest = work.join(format!("apply-{autologin}.jsonl"));
            let args: Vec<String> = [tree.display().to_string(), pay.display().to_string(), "--manifest".into(), manifest.display().to_string()].into();
            anathema_rootapply::run(&args).unwrap();
            assert!(tree.join("usr/local/m27/M27Installer.app/Contents/MacOS/M27Installer").is_file());
            assert!(tree.join("usr/local/m27/installer-mode").is_file());
            for f in ["Contents/Info.plist", "Contents/MacOS/Anathema", "Contents/MacOS/anathema-update-helper"] {
                assert!(tree.join("Applications/Anathema.app").join(f).is_file(), "{f}");
            }
            assert!(!tree.join("Applications/Anathema.app/Contents/_CodeSignature").exists());
            let info = fs::read_to_string(tree.join("Library/Anathema/install.json")).unwrap();
            assert!(info.contains(r#""build": "0123abcd""#), "{info}");
            // 0.1.3 and up: installs whose AnathemaAMFI takes over the AMFI interface, which later loader updates need
            let v = anathema_rootapply::SYSTEM_VERSION;
            assert!(info.contains(&format!(r#""system": "{v}""#)) && info.contains(&format!(r#""kexts": "{v}""#)), "{info}");

            // the record carries the PBKDF2 blob of exactly this password and salt
            let rec = Value::from_file(tree.join("private/var/db/dslocal/nodes/Default/users/mallory.plist")).unwrap();
            let text = |k: &str| rec.as_dictionary().unwrap().get(k).unwrap().as_array().unwrap()[0].as_string().unwrap().to_string();
            assert_eq!(text("name"), "mallory");
            assert_eq!(text("realname"), if full.is_empty() { "mallory" } else { full }, "the login window's name");
            let shd = rec.as_dictionary().unwrap().get("ShadowHashData").unwrap().as_array().unwrap()[0].as_data().unwrap().to_vec();
            let shd = Value::from_reader(std::io::Cursor::new(shd)).unwrap();
            let p = shd.as_dictionary().unwrap().get("SALTED-SHA512-PBKDF2").unwrap().as_dictionary().unwrap();
            assert_eq!(p.get("iterations").unwrap().as_unsigned_integer(), Some(ITERATIONS as u64));
            let salt = p.get("salt").unwrap().as_data().unwrap();
            assert_eq!(p.get("entropy").unwrap().as_data().unwrap(), pbkdf2_sha512(b"correct horse", salt, ITERATIONS, 128));

            let gp = tree.join("Library/Preferences/.GlobalPreferences.plist");
            let zone = fs::read_link(tree.join("private/etc/localtime")).ok();
            if autologin {
                assert!(zone.is_none() && !gp.exists(), "nothing was chosen, nothing is written");
            } else {
                assert_eq!(zone.as_deref(), Some(Path::new("/var/db/timezone/zoneinfo/Europe/Berlin")));
                let gp = Value::from_file(gp).unwrap();
                let gp = gp.as_dictionary().unwrap();
                let text = |k: &str| gp.get(k).unwrap().as_string().unwrap().to_string();
                assert_eq!((text("AppleLocale"), text("Country")), ("de_DE".to_string(), "DE".to_string()));
                assert_eq!(gp.get("AppleLanguages").unwrap().as_array().unwrap()[0].as_string(), Some("de-DE"));
                assert_eq!((text("AppleTemperatureUnit"), text("AppleMeasurementUnits")), ("Celsius".to_string(), "Centimeters".to_string()));
                assert_eq!(gp.get("AppleMetricUnits").unwrap().as_boolean(), Some(true));
            }

            let hi = tree.join("Library/Preferences/com.apple.HIToolbox.plist");
            assert_eq!(hi.exists(), layout.is_some());
            if layout.is_some() {
                let hi = Value::from_file(hi).unwrap();
                let hi = hi.as_dictionary().unwrap();
                assert_eq!(hi.get("AppleCurrentKeyboardLayoutInputSourceID").unwrap().as_string(), Some("com.apple.keylayout.German-DIN-2137"));
                for k in ["AppleEnabledInputSources", "AppleSelectedInputSources"] {
                    let l = hi.get(k).unwrap().as_array().unwrap();
                    assert_eq!(l.len(), 1);
                    let l = l[0].as_dictionary().unwrap();
                    assert_eq!(l.get("InputSourceKind").unwrap().as_string(), Some("Keyboard Layout"));
                    assert_eq!(l.get("KeyboardLayout Name").unwrap().as_string(), Some("German-DIN-2137"));
                    assert_eq!(l.get("KeyboardLayout ID").unwrap().as_signed_integer(), Some(-18133));
                }
            }

            let lw = Value::from_file(tree.join(ll)).unwrap();
            let lw = lw.as_dictionary().unwrap();
            if autologin {
                assert_eq!(lw.get("autoLoginUser").unwrap().as_string(), Some("mallory"));
                assert!(tree.join("private/etc/kcpassword").exists());
            } else {
                assert!(lw.get("autoLoginUser").is_none() && lw.get("autoLoginUserScreenLocked").is_none());
                assert!(!tree.join("private/etc/kcpassword").exists());
            }
        }
        let _ = fs::remove_dir_all(&work);
    }

    #[test]
    fn credentials_match_python() {
        // gen_credentials.py: kcpassword(b"hunter2") and hashlib.pbkdf2_hmac('sha512', b"password", b"salt", 2, 64)
        assert_eq!(kcpassword(b"hunter2").len(), 12);
        assert_eq!(kcpassword(b"hunter2")[0], b'h' ^ 0x7D);
        assert_eq!(&pbkdf2_sha512(b"password", b"salt", 2, 64)[..8], &[0xe1, 0xd9, 0xc1, 0x6a, 0xa6, 0x81, 0x70, 0x8a]);
        assert_eq!(base64(b"ab"), "YWI=");
        assert_eq!(base64(b"abc"), "YWJj");
    }

    /// The idle screen needs a choice of its own: an image is no screen saver, and macOS then plays its video
    #[test]
    fn a_new_account_starts_with_a_still_desktop_and_a_light_screen_saver() {
        let v = Value::from_reader(std::io::Cursor::new(wallpaper_index().unwrap())).unwrap();
        for k in ["AllSpacesAndDisplays", "SystemDefault"] {
            let part = |w: &str| {
                let c = v.as_dictionary()?.get(k)?.as_dictionary()?.get(w)?.as_dictionary()?.get("Content")?.as_dictionary()?;
                let c = c.get("Choices")?.as_array()?[0].as_dictionary()?;
                Some((c.get("Provider")?.as_string()?.to_string(), c.get("Configuration")?.as_data()?.to_vec()))
            };
            assert_eq!(part("Desktop").expect(k).0, "com.apple.wallpaper.extension.image");
            let (provider, config) = part("Idle").expect(k);
            assert_eq!(provider, "com.apple.wallpaper.choice.screen-saver");
            let c = Value::from_reader(std::io::Cursor::new(config)).unwrap();
            let url = c.as_dictionary().unwrap()["module"].as_dictionary().unwrap()["relative"].as_string().unwrap();
            assert_eq!(url, "file:///System/Library/ExtensionKit/Extensions/Hello.appex");
        }
    }

    /// A small cache with a 16 KiB-page signature, laid out as the real ones are (signature at the end).
    fn fake_cache(path: &std::path::Path) {
        let (body, cd_hash_off) = (3 * 4096 + 123u64, 88u32);
        let mut f = vec![0u8; body as usize];
        for (i, b) in f.iter_mut().enumerate() {
            *b = (i * 7 % 251) as u8;
        }
        let mut cd = vec![0u8; cd_hash_off as usize];
        cd[0..4].copy_from_slice(&0xFADE_0C02u32.to_be_bytes());
        cd[16..20].copy_from_slice(&cd_hash_off.to_be_bytes());
        cd[32..36].copy_from_slice(&(body as u32).to_be_bytes());
        cd[36] = 32;
        cd[37] = 2;
        cd[39] = 14;
        cd.extend(vec![0xAB; 32]);
        let cd_len = cd.len() as u32;
        cd[4..8].copy_from_slice(&cd_len.to_be_bytes());
        let mut other = vec![0u8; 20];
        other[0..4].copy_from_slice(&0xFADE_0C01u32.to_be_bytes());
        other[4..8].copy_from_slice(&20u32.to_be_bytes());
        let mut sb = Vec::new();
        let total = 12 + 16 + cd.len() + other.len();
        for w in [0xFADE_0CC0u32, total as u32, 2, 0, 28, 0x10000, 28 + cd.len() as u32] {
            sb.extend(w.to_be_bytes());
        }
        sb.extend(&cd);
        sb.extend(&other);
        f[0x28..0x30].copy_from_slice(&body.to_le_bytes());
        f[0x30..0x38].copy_from_slice(&(sb.len() as u64).to_le_bytes());
        f.extend(sb);
        std::fs::write(path, f).unwrap();
    }

    /// the engine's path is looked for, wherever it is, and nothing is patched when it isn't there exactly once
    #[test]
    fn opencl_engine_path_is_found_by_its_text() {
        let p = super::PATCHES.iter().find(|p| p.at == super::FIND).unwrap();
        assert_eq!((p.old.len(), p.old[0], p.old[p.old.len() - 1]), (p.new.len(), 0, 0));
        let changed: Vec<_> = p.old.iter().zip(p.new).filter(|(o, n)| o != n).collect();
        assert_eq!(changed, [(&b'c', &b'x')]);
        let find = |data: &[u8]| super::place(p, "test", data.len() as u64, &mut |at, b| Ok(b.copy_from_slice(&data[at as usize..at as usize + b.len()])));
        let step = 1usize << 22;
        // at the start, across the border of two pieces at every offset that matters, at the very end
        for at in [0, 1, step - p.old.len(), step - 40, step - 1, step, 2 * step - 3] {
            let mut d = vec![0x41u8; (at + p.old.len()).max(step + 9)];
            d[at..at + p.old.len()].copy_from_slice(p.old);
            assert_eq!(find(&d).unwrap(), at as u64);
            d[at..at + p.old.len()].copy_from_slice(p.new); // patched before
            assert_eq!(find(&d).unwrap(), at as u64);
        }
        let mut d = vec![0u8; step + 5000];
        assert!(find(&d).is_err(), "not there");
        d[100..100 + p.old.len()].copy_from_slice(p.old);
        d[step + 100..step + 100 + p.old.len()].copy_from_slice(p.old);
        assert!(find(&d).is_err(), "there twice");
        // the paths with Versions/A in them (the cache's list of images) are not it
        let other = b"\0/System/Library/Frameworks/OpenCL.framework/Versions/A/Libraries/libcldcpuengine.dylib\0";
        let mut d = vec![0u8; 500];
        d[9..9 + other.len()].copy_from_slice(other);
        assert!(find(&d).is_err(), "another path");
        assert!(find(&[]).is_err());
    }

    #[test]
    fn described_cache_reads_as_the_copied_one() {
        let d = std::env::temp_dir().join(format!("anathema-dcache-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let stock = d.join("stock");
        fake_cache(&stock);
        let rel = super::DRIVERKIT;
        // fake_cache's byte i is i * 7 % 251
        let patch = super::Patch { old_sha256: None, must_fit: true, file: "", at: 5000, old: &[111, 118], new: &[1, 2], what: "test" };
        let src = crate::inputs::Loc::whole(stock.clone());
        super::cache(&src, &d.join("copied"), rel, &[&patch]).unwrap();
        super::cache_described(&src, &d.join("described"), rel, &[&patch]).unwrap();
        let desc = std::fs::read(d.join(format!("described{}", anathema_rootapply::tree::Patched::SUFFIX))).unwrap();
        let p = std::sync::Arc::new(anathema_rootapply::tree::Patched::decode(&desc).unwrap());
        assert_eq!(p.encode(), desc);
        let made = anathema_rootapply::Data::Patched(p.clone()).read().unwrap();
        let copied = std::fs::read(d.join("copied")).unwrap();
        assert_ne!(copied, std::fs::read(&stock).unwrap(), "the signature was replaced");
        assert_eq!(made, copied);
        assert_eq!(copied[4999..5003], [104, 1, 2, 125]);
        // a text looked for ends up in the same place both ways
        let found = super::Patch { old_sha256: None, must_fit: true, file: "", at: super::FIND, old: &[111, 118, 125, 132, 139, 146], new: &[1, 118, 125, 132, 139, 146], what: "test" };
        let once = super::Patch { at: super::FIND, old: b"ANATHEMA-DCACHE", new: b"XNATHEMA-DCACHE", ..found };
        let mut bytes = std::fs::read(&stock).unwrap();
        bytes[7000..7015].copy_from_slice(once.old);
        let marked = d.join("marked");
        std::fs::write(&marked, bytes).unwrap();
        let src2 = crate::inputs::Loc::whole(marked);
        super::cache(&src2, &d.join("copied2"), rel, &[&once]).unwrap();
        super::cache_described(&src2, &d.join("described2"), rel, &[&once]).unwrap();
        let desc2 = std::fs::read(d.join(format!("described2{}", anathema_rootapply::tree::Patched::SUFFIX))).unwrap();
        let p2 = std::sync::Arc::new(anathema_rootapply::tree::Patched::decode(&desc2).unwrap());
        let copied2 = std::fs::read(d.join("copied2")).unwrap();
        assert_eq!(anathema_rootapply::Data::Patched(p2).read().unwrap(), copied2);
        assert_eq!(&copied2[7000..7015], once.new);
        // fake_cache repeats itself: that text is there many times
        assert!(super::cache(&src, &d.join("wrong"), rel, &[&found]).is_err());
        assert!(super::cache_described(&src, &d.join("wrong"), rel, &[&found]).is_err());
        // bytes that are not the expected ones are refused either way
        let wrong = super::Patch { old_sha256: None, must_fit: true, file: "", at: 5000, old: &[0, 0], new: &[1, 2], what: "test" };
        assert!(super::cache(&src, &d.join("wrong"), rel, &[&wrong]).is_err());
        assert!(super::cache_described(&src, &d.join("wrong"), rel, &[&wrong]).is_err());
        // expected bytes known by their hash only: the same result
        let hashed = super::Patch { old: &[], old_sha256: Some("5e1c26b2f7c5b8ae6e0b3da7fcc99b841697e85d65febbb57f24b2b7a199b037"), must_fit: false, ..patch };
        super::cache(&src, &d.join("hashed"), rel, &[&hashed]).unwrap();
        assert_eq!(std::fs::read(d.join("hashed")).unwrap(), copied);
        super::cache_described(&src, &d.join("hashed"), rel, &[&hashed]).unwrap();
        assert_eq!(std::fs::read(d.join(format!("hashed{}", anathema_rootapply::tree::Patched::SUFFIX))).unwrap(), desc);
        let elsewhere = super::Patch { at: 5001, ..hashed };
        // over other bytes such a patch is left out either way, the patches beside it go in, and the log names it
        let log = d.join("log");
        crate::ev::log_to(&log);
        super::cache(&src, &d.join("left"), rel, &[&elsewhere, &patch]).unwrap();
        super::cache_described(&src, &d.join("left"), rel, &[&elsewhere, &patch]).unwrap();
        assert_eq!(std::fs::read(d.join("left")).unwrap(), copied);
        assert_eq!(std::fs::read(d.join(format!("left{}", anathema_rootapply::tree::Patched::SUFFIX))).unwrap(), desc);
        assert_eq!(std::fs::read_to_string(&log).unwrap().matches(&elsewhere.left_out(rel, 5001)).count(), 2);
        // unless it must fit: then other bytes are an error either way, and over its own it goes in as before
        let strict = super::Patch { must_fit: true, ..hashed };
        super::cache(&src, &d.join("strict"), rel, &[&strict]).unwrap();
        assert_eq!(std::fs::read(d.join("strict")).unwrap(), copied);
        let strict = super::Patch { must_fit: true, ..elsewhere };
        let refused = [super::cache(&src, &d.join("wrong"), rel, &[&strict]), super::cache_described(&src, &d.join("wrong"), rel, &[&strict])];
        assert!(refused.iter().all(|r| r.as_ref().is_err_and(|e| format!("{e:#}").contains("other code than expected"))));
        // a patch longer than the bytes it expects (a whole function): refused when they differ, left alone when in place
        let long = super::Patch { old_sha256: None, must_fit: true, file: "", at: 5000, old: &[111, 118], new: &[9, 8, 7, 6, 5], what: "test" };
        let other = super::Patch { old_sha256: None, must_fit: true, file: "", at: 5001, old: &[111, 118], new: &[9, 8, 7, 6, 5], what: "test" };
        super::cache(&src, &d.join("long"), rel, &[&long]).unwrap();
        assert_eq!(std::fs::read(d.join("long")).unwrap()[4999..5006], [104, 9, 8, 7, 6, 5, 146]);
        super::cache(&crate::inputs::Loc::whole(d.join("long")), &d.join("again"), rel, &[&long]).unwrap();
        assert!(super::cache(&src, &d.join("wrong"), rel, &[&other]).is_err());
        assert!(super::cache_described(&src, &d.join("wrong"), rel, &[&other]).is_err());
        // reads that start and end inside edits and inside the stock bytes
        let f = std::fs::File::open(&stock).unwrap();
        for (at, n) in [(0x2c, 9), (0, 4096), (12000, 1000), (copied.len() as u64 - 77, 77)] {
            let mut b = vec![0u8; n];
            p.read_at(&f, at, &mut b).unwrap();
            assert_eq!(b, copied[at as usize..at as usize + n], "at {at}");
        }
        let _ = std::fs::remove_dir_all(&d);
    }
}
