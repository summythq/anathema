//! The job itself, on macOS and as root: draws, keeps the result in `HOME`, hands it to the accounts.

use crate::ident::text;
use crate::plan::{self, Bundle};
use crate::{ident, index};
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::ffi::{CStr, CString, OsStr};
use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{chown, DirBuilderExt, FileExt, MetadataExt, OpenOptionsExt};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};
use std::time::{Duration, Instant};
use std::{fs, io, thread};

/// Root's own folder: `shared.index`, `list.tsv`, `info` (the service's note of language and system build), `stamp`,
/// `passes` (which are done, a bit each), `way` (how the pictures were drawn, and the signs of it) and `placed/UID` (what an account was given).
const HOME: &str = "/Library/Anathema/Icons";
const STORE: &str = "/Library/Caches/com.apple.iconservices.store";
/// On the installer stick only. There the drawing goes on while somebody is logged in: it's the installer's user, and the
/// installed system starts with the result.
const INSTALLER: &str = "/usr/local/m27/installer-mode";
/// Goes up when more or other pictures are drawn: every system then draws what is missing.
const REV: &str = "1";
const INDEX: &str = "store.index";
const INFO: &str = "__cache_info__";
/// The Metal layer: another one may draw icons the old one could not.
const METAL: &str = "/System/Library/Extensions/AnathemaMetal.bundle/Contents/MacOS/AnathemaMetal";
/// How long a pass waits for the service to write its last pictures, and in how many starts of the job it is tried again
/// when some are missing then.
const WRITING: Duration = Duration::from_secs(120);
const TRIES: u32 = 5;
/// The note of an account whose index is to be replaced, not added to.
const EMPTY: &str = "empty";

extern "C" {
    fn icons_draw(name: *const libc::c_char, is_type: libc::c_int, points: libc::c_int, scale: libc::c_int) -> libc::c_int;
    fn icons_bundle(path: *const libc::c_char, id: *mut libc::c_char, point: *mut libc::c_char, n: usize) -> libc::c_int;
    fn icons_reference(path: *const libc::c_char, out: *mut libc::c_char, n: usize) -> libc::c_int;
    fn icons_language(out: *mut libc::c_char, n: usize) -> libc::c_int;
    fn icons_logged_in() -> libc::c_int;
    fn icons_on_battery() -> libc::c_int;
    fn icons_cards(out: *mut libc::c_char, n: usize) -> libc::c_int;
    fn icons_way(out: *mut libc::c_char, n: usize) -> libc::c_int;
    fn icons_restart();
}

fn string(f: impl FnOnce(*mut libc::c_char, usize) -> libc::c_int) -> Option<String> {
    let mut b = [0 as libc::c_char; 1024];
    // SAFETY: the callee writes a C string of at most the given length
    (f(b.as_mut_ptr(), b.len()) != 0).then(|| unsafe { CStr::from_ptr(b.as_ptr()) }.to_string_lossy().into_owned())
}

#[derive(Clone, Copy, PartialEq)]
enum What {
    Dock,
    Apps,
    Pages,
    Extensions,
    Folders,
    Symbols,
}

/// In order of use: Finder's windows, the Apps launcher and the Dock, then System Settings, then small sizes for lists. A
/// picture of 128 points serves 33 to 128. The extensions are asked for once, by secinitd, when an account's app containers
/// are set up: 14 sizes of each, the big ones the dearest of a first login. Apps at scale 2, for few screens, come last.
const PASSES: &[(What, &[(i32, i32)])] = &[
    (What::Dock, &[(128, 1)]),
    (What::Apps, &[(128, 1)]),
    (What::Folders, &[(16, 1), (32, 1), (128, 1)]),
    (What::Symbols, &[(24, 2)]),
    (What::Pages, &[(24, 2), (32, 2), (128, 2)]),
    (What::Apps, &[(32, 1), (16, 1)]),
    (What::Extensions, &[(16, 1), (18, 1), (24, 1), (32, 1), (128, 1), (16, 2), (18, 2), (24, 2), (32, 2), (128, 2), (256, 1), (512, 1), (256, 2), (512, 2)]),
    (What::Apps, &[(128, 2), (32, 2), (16, 2)]),
    (What::Folders, &[(16, 2), (32, 2), (128, 2)]),
];
/// So many of them are what the first look at a desktop needs: some 70 pictures, 20 to 40 s of a processor. They are drawn
/// at once and to the end, even when somebody logs in meanwhile: otherwise the account's own icon service draws the same,
/// behind some 300 others.
const FIRST: usize = 4;
/// The Dock of a new account, in its order. It asks for one icon after the other, waits for each, and is on the screen only
/// when it has them all.
const DOCK: &[&str] = &[
    "Finder", "Apps", "Safari", "Messages", "Mail", "Maps", "Photos", "FaceTime", "Phone", "Calendar", "Contacts", "Reminders", "Notes", "TV", "Music", "Games", "App Store",
    "iPhone Mirroring", "System Settings", "News",
];
const DOCK_FOLDER: &str = "com.apple.downloads-folder";
const FOLDERS: &[&str] = &["public.folder", "com.apple.applications-folder", "com.apple.utilities-folder", "com.apple.downloads-folder", "com.apple.unknown-object"];
/// The sidebar of System Settings.
const SYMBOLS: &[&str] = &[
    "accessibility", "bluetooth", "dark-mode", "desktop", "display", "energy", "gear", "local-network", "notifications", "search", "sound", "vpn", "wallpaper", "wifi",
];
/// What secinitd asked for at a first login of 27.3.
const EXTENSIONS: &[&str] = &[
    "/System/Applications/FindMy.app/Contents/PlugIns/FindMyWidgetItems.appex",
    "/System/Applications/Home.app/Contents/PlugIns/HomeEnergyWidgetsExtension.appex",
    "/System/Applications/Journal.app/Contents/PlugIns/JournalWidgets.appex",
    "/System/Applications/Journal.app/Contents/PlugIns/JournalWidgetsSecure.appex",
    "/System/Applications/Mail.app/Contents/PlugIns/MailCacheDelete.appex",
    "/System/Applications/Stocks.app/Contents/PlugIns/StocksWidget.appex",
    "/System/Applications/VoiceMemos.app/Contents/PlugIns/RecordWidgetExtension.appex",
    "/System/Applications/Weather.app",
    "/System/Library/CoreServices/Screen Time.app/Contents/PlugIns/ScreenTimeWidgetIntentsExtension.appex",
    "/System/Library/ExtensionKit/Extensions/AppleIDSettings.appex",
    "/System/Library/ExtensionKit/Extensions/com.apple.fskit.msdos.appex",
];

fn bundle(path: &str) -> Option<(Bundle, String)> {
    let m = fs::metadata(path).ok()?;
    let c = CString::new(path).ok()?;
    let mut point = [0 as libc::c_char; 1024];
    // SAFETY: both buffers hold n bytes
    let id = string(|b, n| unsafe { icons_bundle(c.as_ptr(), b, point.as_mut_ptr(), n) })?;
    let point = unsafe { CStr::from_ptr(point.as_ptr()) }.to_string_lossy().into_owned();
    Some((Bundle { path: path.into(), id, secs: m.mtime(), nanos: m.mtime_nsec() as u32 }, point))
}

/// macOS's own apps and ours. Never what a person installed: the list and its pictures are for every account.
fn bundles(what: What) -> Vec<Bundle> {
    let inside = |d: &str, ext: &str| {
        let mut v: Vec<String> = fs::read_dir(d).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.extension() == Some(OsStr::new(ext))).filter_map(|p| p.to_str().map(Into::into)).collect();
        v.sort();
        v
    };
    match what {
        What::Apps => {
            // ours is the first that Finder and the launcher show
            let mut v = vec!["/Applications/Anathema.app".into()];
            v.extend(inside("/System/Applications", "app"));
            v.extend(inside("/System/Applications/Utilities", "app"));
            v.extend(["/System/Library/CoreServices/Finder.app", "/System/Cryptexes/App/System/Applications/Safari.app"].map(Into::into));
            // named by their path only, as Finder and the Dock do
            // the Dock's first, the rest stays in the order Finder and the launcher show it
            v.sort_by_key(|p| in_dock(p).unwrap_or(DOCK.len()));
            v.iter().filter_map(|p| bundle(p)).map(|(b, _)| Bundle { id: String::new(), ..b }).collect()
        }
        What::Pages => inside("/System/Library/ExtensionKit/Extensions", "appex").iter().filter_map(|p| bundle(p)).filter(|(_, point)| point == "com.apple.Settings.extension.ui").map(|(b, _)| b).collect(),
        What::Extensions => EXTENSIONS.iter().filter_map(|p| bundle(p)).map(|(b, _)| Bundle { id: String::new(), ..b }).collect(),
        What::Dock => bundles(What::Apps).into_iter().take_while(|b| in_dock(&b.path).is_some()).collect(),
        What::Folders | What::Symbols => Vec::new(),
    }
}

fn in_dock(path: &str) -> Option<usize> {
    Path::new(path).file_stem().and_then(|n| DOCK.iter().position(|d| OsStr::new(d) == n))
}

struct OnDrop<F: Fn()>(F);
impl<F: Fn()> Drop for OnDrop<F> {
    fn drop(&mut self) {
        (self.0)()
    }
}

fn say(s: impl std::fmt::Display) {
    println!("anathema-icons: {s}");
}

fn cache_folder() -> io::Result<PathBuf> {
    let mut b = [0u8; 1024];
    // SAFETY: confstr writes at most b.len() bytes and returns the length with the zero. It makes the folder if it's missing.
    let n = unsafe { libc::confstr(libc::_CS_DARWIN_USER_CACHE_DIR, b.as_mut_ptr().cast(), b.len()) };
    if n < 2 || n > b.len() {
        return Err(io::Error::last_os_error());
    }
    Ok(PathBuf::from(OsStr::from_bytes(&b[..n - 1])).join("com.apple.iconservices"))
}

/// Writes beside the file and renames, so that nobody ever sees half of it, also after a power cut: every program that
/// draws an icon maps the index, and crashes when the table in it is longer than the file.
fn put(path: &Path, data: &[u8], mode: u32) -> io::Result<()> {
    let tmp = path.with_extension("anathema-new");
    let _ = fs::remove_file(&tmp);
    let mut f = fs::OpenOptions::new().write(true).create_new(true).mode(mode).open(&tmp)?;
    f.write_all(data)?;
    // SAFETY: a file of ours. The data reach the disk before the new name does; waiting for the disk itself (F_FULLFSYNC)
    // isn't needed for that, and would hold up everybody else's writing.
    if unsafe { libc::fcntl(f.as_raw_fd(), libc::F_BARRIERFSYNC) } != 0 {
        f.sync_all()?;
    }
    fs::rename(&tmp, path)
}

fn home(name: &str) -> PathBuf {
    Path::new(HOME).join(name)
}

fn picture(id: &ident::Id) -> PathBuf {
    Path::new(STORE).join(format!("{}.isdata", text(id)))
}

/// What the pictures depend on: other than this, everything is drawn anew.
fn stamp() -> String {
    // SAFETY: as for the others; sysctl gets the length and writes the zero itself
    let build = string(|b, mut n| (unsafe { libc::sysctlbyname(c"kern.osversion".as_ptr(), b.cast(), &mut n, std::ptr::null_mut(), 0) } == 0).into()).unwrap_or_default();
    let language = string(|b, n| unsafe { icons_language(b, n) }).unwrap_or_default();
    format!("{REV} {build} {language}\n")
}

/// Draws one pass; false when it stopped because somebody logged in. Calls `meanwhile` every few seconds, when it is `urgent`
/// every second: a login can come at any time, and then every icon the account already has counts.
fn draw(what: What, sizes: &[(i32, i32)], threads: usize, urgent: bool, stop: &(dyn Fn() -> bool + Sync), meanwhile: impl Fn()) -> bool {
    let named = |v: Vec<Bundle>| v.into_iter().filter_map(|b| Some((CString::new(b.path).ok()?, 0)));
    let names: Vec<(CString, i32)> = match what {
        What::Dock => named(bundles(what)).chain([(CString::new(DOCK_FOLDER).unwrap(), 1)]).collect(),
        What::Folders => FOLDERS.iter().map(|t| (CString::new(*t).unwrap(), 1)).collect(),
        What::Symbols => SYMBOLS.iter().map(|t| (CString::new(format!("com.apple.graphic-icon.{t}")).unwrap(), 1)).chain([(c"com.apple.application-icon.siri".into(), 1)]).collect(),
        _ => named(bundles(what)).collect(),
    };
    let work: Vec<_> = sizes.iter().flat_map(|s| names.iter().map(move |n| (n, s))).collect();
    let (next, stopped) = (AtomicUsize::new(0), AtomicBool::new(false));
    let left = AtomicUsize::new(threads);
    thread::scope(|s| {
        let run = || {
            if urgent {
                // the icon service works at the priority of whoever asks. The Dock of somebody who logs in now asks for these
                // very pictures, one after the other, and isn't there before it has them.
                // SAFETY: changes this thread only
                unsafe { libc::pthread_set_qos_class_self_np(libc::qos_class_t::QOS_CLASS_USER_INTERACTIVE, 0) };
            }
            let _end = OnDrop(|| drop(left.fetch_sub(1, Relaxed)));
            loop {
                let Some(((name, is_type), (points, scale))) = work.get(next.fetch_add(1, Relaxed)) else { break };
                if stopped.load(Relaxed) || stop() {
                    stopped.store(true, Relaxed);
                    break;
                }
                // SAFETY: a C string and numbers; AppKit's drawing into an own bitmap is allowed on any thread
                unsafe { icons_draw(name.as_ptr(), *is_type, *points, *scale) };
            }
        };
        for _ in 0..threads {
            s.spawn(run);
        }
        let mut t = Instant::now();
        while left.load(Relaxed) > 0 {
            thread::sleep(Duration::from_millis(100));
            if t.elapsed() >= Duration::from_secs(if urgent { 1 } else { 3 }) && !stopped.load(Relaxed) {
                meanwhile();
                t = Instant::now();
            }
        }
    });
    !stopped.load(Relaxed)
}

/// Adds what root's index has by now to ours, for the accounts and for an installation. Of the passes up to `pass`: looking
/// through the hundreds of extensions takes seconds right after a start, and the Dock doesn't need them. Returns how many
/// there are, and how many are drawn but not in the store yet: another service writes the files, later than the index.
fn publish(pass: usize) -> Result<(usize, usize), Box<dyn std::error::Error>> {
    let from = cache_folder()?;
    let mut all = index::read(&fs::read(from.join(INDEX))?)?;
    let new = all.clone();
    // the service writes its index through a mapping: a power cut takes what was drawn last out of it, not out of ours
    all.extend(fs::read(home("shared.index")).ok().and_then(|b| index::read(&b).ok()).unwrap_or_default());
    let drawn: Vec<Bundle> = [What::Apps, What::Pages, What::Extensions].into_iter().filter(|w| PASSES[..=pass].iter().any(|p| p.0 == *w || *w == What::Apps)).flat_map(bundles).collect();
    let exists = |p: &ident::Id| fs::metadata(picture(p)).is_ok_and(|m| m.len() > 0);
    let shared = plan::shared(&all, &drawn, exists);
    let missing = plan::shared(&new, &drawn, |p| !exists(p)).len();
    put(&home("shared.index"), &index::write(&shared), 0o600)?;
    put(&home("list.tsv"), plan::list(&drawn).as_bytes(), 0o600)?;
    put(&home("info"), &fs::read(from.join(INFO))?, 0o600)?;
    Ok((shared.len(), missing))
}

/// How many pictures of apps the service was asked for and did not make: it was stopped, or gave up on a PC too busy.
fn undrawn(what: What, sizes: &[(i32, i32)]) -> Result<usize, Box<dyn std::error::Error>> {
    if !matches!(what, What::Dock | What::Apps) {
        return Ok(0);
    }
    let have: HashSet<_> = index::read(&fs::read(cache_folder()?.join(INDEX))?)?.iter().map(|e| (e.id(), e.size().0 as i32, e.size().1 as i32)).collect();
    Ok(bundles(what).iter().filter_map(plan::path_name).flat_map(|n| sizes.iter().map(move |s| (n, s.0, s.1))).filter(|q| !have.contains(q)).count())
}

/// Accounts of people: macOS counts them from 501.
fn accounts() -> Vec<(u32, u32)> {
    let mut v = Vec::new();
    // SAFETY: one thread, and each record is read before the next call
    unsafe {
        libc::setpwent();
        while let Some(p) = libc::getpwent().as_ref() {
            if (501..0x7FFF_FFFE).contains(&p.pw_uid) {
                v.push((p.pw_uid, p.pw_gid));
            }
        }
        libc::endpwent();
    }
    v.sort();
    v.dedup();
    v
}

fn sha(b: &[u8]) -> String {
    Sha256::digest(b).iter().map(|b| format!("{b:02x}")).collect()
}

/// Has the account itself add these entries: root never writes into a folder that belongs to somebody else. `anew`: they
/// replace what it has.
fn give(uid: u32, gid: u32, info: &[u8], file: &[u8], anew: bool) -> io::Result<bool> {
    let args: &[&str] = if anew { &["icons", "receive", "anew"] } else { &["icons", "receive"] };
    let mut child = Command::new(std::env::current_exe()?).args(args).uid(uid).gid(gid).current_dir("/").env_clear().stdin(Stdio::piped()).spawn()?;
    let mut to = child.stdin.take().ok_or(io::ErrorKind::BrokenPipe)?;
    to.write_all(&(info.len() as u32).to_le_bytes()).and_then(|_| to.write_all(info)).and_then(|_| to.write_all(file))?;
    drop(to);
    Ok(child.wait()?.success())
}

/// Gives every account the shared entries, with the names of this disk.
fn place_all() -> Result<(), Box<dyn std::error::Error>> {
    let shared = index::read(&fs::read(home("shared.index"))?)?;
    let shared: Vec<_> = shared.into_iter().filter(|e| fs::metadata(picture(&e.picture())).is_ok_and(|m| m.len() > 0)).collect();
    let info = fs::read(home("info"))?;
    let drawn = plan::parse(&fs::read_to_string(home("list.tsv"))?);
    let entries = plan::for_account(&shared, &drawn, |p| {
        let m = fs::metadata(p).ok()?;
        let c = CString::new(p).ok()?;
        // SAFETY: as for the others
        Some((m.mtime(), m.mtime_nsec() as u32, string(|b, n| unsafe { icons_reference(c.as_ptr(), b, n) })))
    });
    let file = index::write(&entries);
    index::read(&file)?;
    let sum = sha(&file);
    let _ = fs::DirBuilder::new().mode(0o700).create(home("placed"));
    for (uid, gid) in accounts() {
        let note = home("placed").join(uid.to_string());
        let before = fs::read_to_string(&note).unwrap_or_default();
        if before == sum {
            continue;
        }
        if give(uid, gid, &info, &file, before == EMPTY)? {
            put(&note, sum.as_bytes(), 0o600)?;
        } else {
            say(format!("account {uid} could not take the icons"));
        }
    }
    Ok(())
}

/// Runs as the account: adds the entries from root to the account's own index, and only adds. What the account has stays as
/// it is and in front. An index of another language is replaced: macOS itself would throw it away. One of another system
/// build keeps everything but the names we have new pictures for, which macOS would go on showing as they were.
/// The account may be logged in: the old file is then marked as replaced, the way the icon service does it itself when it
/// makes a larger one, and everybody who has it open turns to the new one.
/// `anew`: the pictures it names were drawn in a way that is over (`forget`), and nothing of it is kept.
pub fn receive(anew: bool) -> Result<(), Box<dyn std::error::Error>> {
    let mut all = Vec::new();
    io::stdin().take(64 << 20).read_to_end(&mut all)?;
    let n = u32::from_le_bytes(all.get(..4).ok_or("nothing")?.try_into()?) as usize;
    let (info, file) = all[4..].split_at_checked(n).ok_or("cut")?;
    let ours = index::read(file)?;
    let to = cache_folder()?;
    let had = fs::read(to.join(INFO)).unwrap_or_default();
    let keep = !anew && (had.is_empty() || plan::language(&had) == plan::language(info));
    let same_build = had.is_empty() || had == info;
    let _ = fs::DirBuilder::new().mode(0o711).create(&to);
    // what the service wrote into the file between our reading and its replacement goes into the next try
    let mut late: Vec<index::Entry> = Vec::new();
    for _ in 0..5 {
        let old = match fs::OpenOptions::new().read(true).write(true).custom_flags(libc::O_NOFOLLOW).open(to.join(INDEX)) {
            Ok(f) => Some(f),
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            Err(e) => return Err(e.into()),
        };
        let theirs = match &old {
            Some(f) if keep => settled(f)?,
            _ => Vec::new(),
        };
        let entries = plan::merge(&theirs, &late, &ours, same_build);
        put(&to.join(INDEX), &index::write(&entries), 0o600)?;
        put(&to.join(INFO), info, 0o644)?;
        let Some(old) = old else { break };
        old.write_at(&[0], index::VALID)?;
        if !keep {
            break;
        }
        late = settled(&old)?.into_iter().filter(|e| !theirs.contains(e)).collect();
        if late.is_empty() {
            break;
        }
    }
    Ok(())
}

/// The entries of an index that its service may be writing to. An empty or replaced file has none. A file that stays
/// unreadable is an error, and the caller leaves it alone: it is the account's, and macOS knows best what to do with it.
fn settled(f: &fs::File) -> Result<Vec<index::Entry>, &'static str> {
    let mut last = "unreadable";
    for _ in 0..10 {
        let mut b = vec![0; f.metadata().map_or(0, |m| m.len().min(64 << 20)) as usize];
        if b.is_empty() {
            return Ok(Vec::new());
        }
        if f.read_exact_at(&mut b, 0).is_ok() {
            // we may have marked it as replaced ourselves
            b[index::VALID as usize] = 1;
            match index::read(&b) {
                Ok(e) => return Ok(e),
                Err(e) => last = e,
            }
        }
        thread::sleep(Duration::from_millis(50));
    }
    Err(last)
}

/// What decides how icons are drawn, as far as it can be seen before one is: the cards, and which Metal layer is there.
fn signs() -> String {
    let cards = string(|b, n| unsafe { icons_cards(b, n) }).unwrap_or_default();
    let layer = fs::metadata(METAL).map_or(String::new(), |m| format!("{} {}", m.len(), m.mtime()));
    format!("{cards}; layer {layer}")
}

fn way() -> Option<String> {
    string(|b, n| unsafe { icons_way(b, n) })
}

fn note_way(way: &str, signs: &str) -> io::Result<()> {
    put(&home("way"), format!("{way}\n{signs}\n").as_bytes(), 0o600)
}

/// A PC that got a card, or Metal: what was drawn before, by the processor, may be wrong (some icons need Metal and are
/// empty squares without), and macOS would show it for ever, since for it nothing has changed. When the signs are others
/// than last time, one picture is drawn to see how it is done now, and when that is another way too, all pictures go.
fn check_way() -> Result<(), Box<dyn std::error::Error>> {
    let signs = signs();
    let note = fs::read_to_string(home("way")).unwrap_or_default();
    let mut lines = note.lines();
    let (old, old_signs) = (lines.next(), lines.next());
    if old_signs == Some(&signs) {
        return Ok(());
    }
    // the first start on this system: whatever is there was drawn before this job existed, and then without Metal
    let Ok(index) = fs::read(cache_folder()?.join(INDEX)) else { return Ok(()) };
    let had = index::read(&index).unwrap_or_default();
    // one that isn't there yet: a stored one tells nothing
    let Some(new) = bundles(What::Apps).into_iter().find(|b| !had.iter().any(|e| Some(e.id()) == plan::path_name(b) && e.size() == (512.0, 1))) else { return Ok(()) };
    // SAFETY: a C string and numbers
    unsafe { icons_draw(CString::new(new.path)?.as_ptr(), 0, 512, 1) };
    let Some(now) = way() else { return Ok(()) };
    let old = old.unwrap_or("software");
    if old != now {
        say(format!("icons were drawn by: {old}; now by: {now}. All of them are drawn again"));
        forget()?;
    }
    Ok(note_way(&now, &signs)?)
}

/// Empties the accounts' indexes, then root's, then the store: no index ever names a picture that is gone. The accounts
/// are given the new pictures as they come.
fn forget() -> Result<(), Box<dyn std::error::Error>> {
    let cache = cache_folder()?;
    let info = fs::read(cache.join(INFO))?;
    let _ = fs::DirBuilder::new().mode(0o700).create(home("placed"));
    for (uid, gid) in accounts() {
        // the note first: were we stopped here, the next hand-over would replace what the account has
        put(&home("placed").join(uid.to_string()), EMPTY.as_bytes(), 0o600)?;
        if !give(uid, gid, &info, &index::write(&[]), true)? {
            say(format!("account {uid}: its icons could not be emptied"));
        }
    }
    for f in ["passes", "tries", "shared.index"] {
        let _ = fs::remove_file(home(f));
    }
    if let Ok(f) = fs::OpenOptions::new().write(true).open(cache.join(INDEX)) {
        f.write_all_at(&[0], index::VALID)?;
    }
    fs::remove_file(cache.join(INDEX))?;
    // SAFETY: no arguments
    unsafe { icons_restart() };
    for e in fs::read_dir(STORE)?.flatten() {
        if e.path().extension() == Some(OsStr::new("isdata")) {
            let _ = fs::remove_file(e.path());
        }
    }
    Ok(())
}

/// Which passes are done, a bit each. A pass is done when its pictures are in the store, not when they are drawn.
struct Done {
    done: u32,
    /// drawn, with pictures still to be written
    open: u32,
    /// starts of the job that ended with pictures missing
    tries: u32,
    lacking: bool,
}

impl Done {
    fn load() -> Self {
        let n = |f: &str| fs::read_to_string(home(f)).ok().and_then(|s| s.trim().parse().ok()).unwrap_or(0);
        Done { done: n("passes"), open: 0, tries: n("tries"), lacking: false }
    }
    fn close(&mut self) -> io::Result<()> {
        self.done |= std::mem::take(&mut self.open);
        put(&home("passes"), self.done.to_string().as_bytes(), 0o600)
    }
    /// Something is missing: whether the next start of the job is to try again.
    fn again(&mut self) -> bool {
        self.lacking = true;
        self.tries + 1 < TRIES
    }
    /// Gives the service time to write the pictures of the passes before `n`, and hands them over as they come. Those that
    /// don't come are for the next start of the job, a few times.
    fn wait(&mut self, n: usize) -> Result<(), Box<dyn std::error::Error>> {
        if self.open == 0 {
            return Ok(());
        }
        let t = Instant::now();
        let mut missing = publish(n)?.1;
        while missing > 0 && t.elapsed() < WRITING {
            place_all()?;
            thread::sleep(Duration::from_secs(1));
            missing = publish(n)?.1;
        }
        place_all()?;
        if missing > 0 {
            say(format!("{missing} pictures are drawn but not stored after {:.0} s", t.elapsed().as_secs_f32()));
            if self.again() {
                self.open = 0;
                return Ok(());
            }
        }
        Ok(self.close()?)
    }
}

/// What launchd starts at boot, when an account is made, and every few minutes.
pub fn run() -> Result<(), Box<dyn std::error::Error>> {
    let _ = fs::DirBuilder::new().mode(0o700).create(HOME);
    check_way()?;
    let now = stamp();
    if fs::read_to_string(home("stamp")).ok().as_ref() != Some(&now) {
        for f in ["passes", "tries", "shared.index"] {
            let _ = fs::remove_file(home(f));
        }
        put(&home("stamp"), now.as_bytes(), 0o600)?;
    } else if home("shared.index").exists() {
        place_all()?;
    }
    let mut state = Done::load();
    let r = passes(&mut state);
    // also after a pass that was stopped: what was drawn before it may still be on its way
    state.wait(PASSES.len() - 1)?;
    if state.lacking {
        put(&home("tries"), (state.tries + 1).to_string().as_bytes(), 0o600)?;
    } else {
        let _ = fs::remove_file(home("tries"));
    }
    r
}

fn passes(state: &mut Done) -> Result<(), Box<dyn std::error::Error>> {
    let installer = Path::new(INSTALLER).exists();
    // SAFETY: no arguments
    let somebody = || !installer && unsafe { icons_logged_in() != 0 };
    let battery = || !installer && unsafe { icons_on_battery() != 0 };
    let cpus = thread::available_parallelism().map_or(1, |n| n.get());
    // installed or updated while somebody works: nothing is urgent then
    let late = somebody() && uptime() > Duration::from_secs(900);
    if late {
        background();
    }
    for (n, (what, sizes)) in PASSES.iter().enumerate() {
        if state.done & 1 << n != 0 {
            continue;
        }
        if n == FIRST {
            state.wait(n - 1)?;
        }
        let working = somebody();
        if n >= FIRST {
            if battery() || working && !idle(cpus) {
                return Ok(());
            }
            if working {
                // the account's own icon service was asked for these long ago
                if *what == What::Extensions {
                    continue;
                }
                background();
            }
        }
        let t = Instant::now();
        let whole = draw(*what, sizes, if n >= FIRST && working { 1 } else { cpus.min(4) }, n < FIRST && !late, &|| n >= FIRST && (battery() || somebody() != working), || {
            // the service writes its index while we read it: a try that fails is simply followed by the next
            if publish(n).is_ok() {
                let _ = place_all();
            }
        });
        let (have, missing) = publish(n)?;
        say(format!("pass {} of {}: {:.0} s, {have} pictures, {missing} on their way, {}, {:.0} s after the start", n + 1, PASSES.len(), t.elapsed().as_secs_f32(), if whole { "done" } else { "stopped" }, uptime().as_secs_f32()));
        let undrawn = if whole { undrawn(*what, sizes)? } else { 0 };
        if undrawn > 0 {
            say(format!("{undrawn} of them could not be drawn"));
        }
        if whole && (undrawn == 0 || !state.again()) {
            state.open |= 1 << n;
        }
        if missing == 0 {
            state.close()?;
        }
        place_all()?;
        if !home("way").exists() {
            if let Some(way) = way() {
                note_way(&way, &signs())?;
            }
        }
        // beside somebody's work one at a time: launchd starts the job again in a few minutes
        if !whole || n >= FIRST && working {
            break;
        }
    }
    Ok(())
}

fn uptime() -> Duration {
    let mut t = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: writes one timespec
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut t) };
    Duration::from_secs(t.tv_sec as u64)
}

/// Processor, disk and network only when nobody else wants them, from now on; the icon service follows its caller.
fn background() {
    // SAFETY: numbers only
    unsafe { libc::setpriority(libc::PRIO_DARWIN_PROCESS, 0, libc::PRIO_DARWIN_BG) };
}

/// Whether the last minute left most of the processors free.
fn idle(cpus: usize) -> bool {
    let mut load = [0f64; 1];
    // SAFETY: room for the one number asked for
    unsafe { libc::getloadavg(load.as_mut_ptr(), 1) == 1 && load[0] < cpus as f64 / 4.0 }
}

/// For install-to-disk.sh, after the copy: the pictures and the list drawn meanwhile go to the new disk. Its own first start
/// makes the accounts' indexes from them, because only there the names are known.
pub fn hand_over(to: &Path) -> Result<(), Box<dyn std::error::Error>> {
    let (home_to, store_to) = (to.join(&HOME[1..]), to.join(&STORE[1..]));
    let _ = fs::DirBuilder::new().mode(0o700).create(&home_to);
    // the copy has no indexes yet, whatever the accounts here were given
    let _ = fs::remove_dir_all(home_to.join("placed"));
    let shared = index::read(&fs::read(home("shared.index"))?)?;
    let mut copied = 0;
    for id in shared.iter().map(|e| e.picture()) {
        let from = picture(&id);
        let dst = store_to.join(from.file_name().ok_or("no name")?);
        if !dst.exists() {
            let m = fs::metadata(&from)?;
            put(&dst, &fs::read(&from)?, 0o644)?;
            chown(&dst, Some(m.uid()), Some(m.gid()))?;
            copied += 1;
        }
    }
    // the list last: without it the new system draws for itself
    for f in ["info", "list.tsv", "stamp", "way", "passes", "shared.index"] {
        if let Ok(b) = fs::read(home(f)) {
            put(&home_to.join(f), &b, 0o600)?;
        }
    }
    say(format!("{} pictures for the new disk, {copied} of them copied now", shared.len()));
    Ok(())
}
