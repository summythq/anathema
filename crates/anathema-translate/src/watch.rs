//! Changed paths under the watched folders, from FSEvents.

use std::path::PathBuf;
use std::sync::mpsc::Receiver;

#[cfg(not(target_os = "macos"))]
pub fn watch(_: &[PathBuf]) -> anyhow::Result<Receiver<PathBuf>> {
    anyhow::bail!("watching needs macOS (FSEvents); use --once")
}

#[cfg(target_os = "macos")]
pub fn watch(roots: &[PathBuf]) -> anyhow::Result<Receiver<PathBuf>> {
    mac::watch(roots)
}

#[cfg(target_os = "macos")]
mod mac {
    use std::ffi::{c_char, c_void, CStr, CString, OsStr};
    use std::os::unix::ffi::OsStrExt;
    use std::path::PathBuf;
    use std::sync::mpsc::{channel, Receiver, Sender};

    const UTF8: u32 = 0x0800_0100;
    const SINCE_NOW: u64 = u64::MAX;
    const FILE_EVENTS: u32 = 0x10;

    #[repr(C)]
    struct Context {
        version: isize,
        info: *mut c_void,
        retain: *const c_void,
        release: *const c_void,
        describe: *const c_void,
    }

    type Callback = extern "C" fn(*const c_void, *mut c_void, usize, *const *const c_char, *const u32, *const u64);

    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        static kCFTypeArrayCallBacks: c_void;
        fn CFStringCreateWithCString(a: *const c_void, s: *const c_char, enc: u32) -> *const c_void;
        fn CFArrayCreate(a: *const c_void, v: *const *const c_void, n: isize, cb: *const c_void) -> *const c_void;
    }

    #[link(name = "CoreServices", kind = "framework")]
    extern "C" {
        fn FSEventStreamCreate(
            a: *const c_void,
            cb: Callback,
            ctx: *const Context,
            paths: *const c_void,
            since: u64,
            latency: f64,
            flags: u32,
        ) -> *mut c_void;
        fn FSEventStreamSetDispatchQueue(s: *mut c_void, q: *mut c_void);
        fn FSEventStreamStart(s: *mut c_void) -> u8;
    }

    extern "C" {
        fn dispatch_queue_create(label: *const c_char, attr: *const c_void) -> *mut c_void;
    }

    extern "C" fn changed(_: *const c_void, info: *mut c_void, n: usize, paths: *const *const c_char, _: *const u32, _: *const u64) {
        // SAFETY: info is the leaked Sender below; without kFSEventStreamCreateFlagUseCFTypes
        // paths is an array of n C strings valid for this call.
        unsafe {
            let tx = &*(info as *const Sender<PathBuf>);
            for i in 0..n {
                let p = CStr::from_ptr(*paths.add(i));
                let _ = tx.send(PathBuf::from(OsStr::from_bytes(p.to_bytes())));
            }
        }
    }

    /// The stream and its queue live as long as the daemon, so nothing is released.
    pub fn watch(roots: &[PathBuf]) -> anyhow::Result<Receiver<PathBuf>> {
        let (tx, rx) = channel();
        let info = Box::into_raw(Box::new(tx)) as *mut c_void;
        // SAFETY: plain CoreFoundation/FSEvents calls with NUL-terminated strings and checked results.
        unsafe {
            let mut strings = vec![];
            for r in roots {
                let c = CString::new(r.as_os_str().as_bytes())?;
                let s = CFStringCreateWithCString(std::ptr::null(), c.as_ptr(), UTF8);
                anyhow::ensure!(!s.is_null(), "unusable watch path {}", r.display());
                strings.push(s);
            }
            let array = CFArrayCreate(std::ptr::null(), strings.as_ptr(), strings.len() as isize, &kCFTypeArrayCallBacks);
            let ctx = Context { version: 0, info, retain: std::ptr::null(), release: std::ptr::null(), describe: std::ptr::null() };
            let stream = FSEventStreamCreate(std::ptr::null(), changed, &ctx, array, SINCE_NOW, 1.0, FILE_EVENTS);
            anyhow::ensure!(!stream.is_null(), "FSEventStreamCreate failed");
            let queue = dispatch_queue_create(c"net.summyt.anathema.translated.fsevents".as_ptr(), std::ptr::null());
            FSEventStreamSetDispatchQueue(stream, queue);
            anyhow::ensure!(FSEventStreamStart(stream) != 0, "FSEventStreamStart failed");
        }
        Ok(rx)
    }
}
