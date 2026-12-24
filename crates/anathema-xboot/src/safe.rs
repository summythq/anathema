//! `\anathema\xargs-safe.txt`: other boot arguments for the start after one that went wrong, such as a graphics
//! driver that leaves the screen black. The PC may be switched off by hand then, so this cannot rest on what the last run
//! left in RAM: `\anathema\xstarted` is written before the kernel starts, and macOS removes it when it shuts down or
//! restarts in good order (tools/m27/r273/pipeline/guest/anathema-started.sh). A start that finds the file knows the one before never got that far.

pub const FULL: u8 = b'1';
pub const SAFE_ONCE: u8 = b'2';
pub const RETRY: u8 = b'3';
pub const SAFE: u8 = b'4';

/// What the mark says about this start: whether it takes the safe arguments, and the mark it leaves. The first bad end
/// gives one safe start, then the full arguments get a second chance; when that ends badly too it stays safe until
/// macOS or the user removes the file. An empty or foreign file counts as none.
pub fn next(mark: Option<&[u8]>) -> (bool, u8) {
    match mark.and_then(|m| m.first()) {
        Some(&FULL) => (true, SAFE_ONCE),
        Some(&SAFE_ONCE) => (false, RETRY),
        Some(&RETRY | &SAFE) => (true, SAFE),
        _ => (false, FULL),
    }
}
