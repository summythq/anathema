//! `update`: links the signed drivers the companion staged in `anathema/drivers/` into a new kernel collection and
//! puts it on the EFI partition. Anything root can write there, so nothing is linked unless the signed manifest lists
//! it by hash, and only `anathema/` is ever written. The partition is read and written raw, never mounted. What was
//! linked is kept in a root owned store with its signed manifest, so the next update keeps it.

use crate::{default_cache, ev, fail, kc, Args};
use anathema_update::blockdev::{Aligned, Dev};
use anathema_update::drivers::{
    drivers_mark, feature_on, files_in, read_if, remove_staged, restore, set_drivers_mark, write_new, NOT_ON, SIGNED, WANTED_BUILD, WANTED_DIR,
};
use anathema_update::esp::EspOpener;
use anathema_update::manifest::{self, Manifest, DRIVERS_DIR};
use anathema_update::revoked::{self, Channel};
use anathema_update::state::{read_install, write_atomic, set_kernel_held, write_install, Paths, KERNEL_HELD};
use anathema_update::store::{self, Driver, Signed};
use anathema_update::updater::{exists, open_fs, remove_if, sha_hex, sha_of_esp_file, PENDING};
use anyhow::{anyhow, Context, Result};
use ed25519_dalek::VerifyingKey;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

/// The assets of the release tagged `revoked` (docs/companion-app.md).
const REVOKED_URL: &str = "https://github.com/summythq/anathema/releases/download/revoked/";
/// What this command replaces, under `anathema/`.
const WRITTEN: [&str; 2] = ["xkernel", "xkc.bin"];
const PREV_DIR: &str = "anathema/prev";

type Root<'a> = fatfs::Dir<'a, Box<dyn Dev>>;

struct Env<'a> {
    esp: &'a dyn EspOpener,
    key: VerifyingKey,
    /// The current list of withdrawn updates, from the release.
    online: &'a dyn Fn() -> Result<Signed>,
    /// Links with the kexts under the first folder in place of the assets' copies; xkernel and xkc.bin go in the second.
    link: &'a dyn Fn(&Path, &Path) -> Result<()>,
    /// The drivers applied before, one folder per signed manifest.
    store: &'a Path,
    /// `/`, where install.json, features.json and the drivers high-water mark are.
    root: &'a Path,
    /// Who may own features.json.
    features_owner_ok: &'a dyn Fn(u32) -> bool,
}

/// `--esp-image`: a bare FAT32 image (tests and dry runs).
struct Image(PathBuf);

impl EspOpener for Image {
    fn open(&self) -> Result<Box<dyn Dev>, String> {
        let dev = fs::OpenOptions::new().read(true).write(true).open(&self.0).and_then(|f| Aligned::new(f, None));
        Ok(Box::new(dev.map_err(|e| format!("{}: {e}", self.0.display()))?))
    }
}

/// The ESP of the running install, by the boot-uuid it booted with.
#[cfg(target_os = "macos")]
fn running_esp() -> Result<Box<dyn EspOpener>> {
    use anathema_update::{esp::Discovering, mac};
    Ok(Box::new(Discovering::new(mac::MacDisks, mac::chosen_boot_uuid().map_err(|e| anyhow!(e))?)))
}

#[cfg(not(target_os = "macos"))]
fn running_esp() -> Result<Box<dyn EspOpener>> {
    fail("platform", "finding the boot partition only works on the installed Anathema", "run update there, or pass --esp-image")
}

fn fetch_list() -> Result<Signed> {
    let client = anathema_media::http::client()?;
    // no retries: offline is normal here, and the copy on the boot partition is used then
    let get = |name: &str| -> Result<Vec<u8>> {
        let r = client.get(format!("{REVOKED_URL}{name}")).timeout(std::time::Duration::from_secs(30)).send()?.error_for_status()?;
        let mut out = Vec::new();
        r.take(manifest::MANIFEST_MAX + 1).read_to_end(&mut out)?;
        Ok(out)
    };
    Ok((get(revoked::LIST)?, get(revoked::SIGNATURE)?))
}

pub fn run(a: &Args) -> Result<()> {
    let out = PathBuf::from(a.need("out")?);
    let assets = PathBuf::from(a.need("assets")?);
    let cache = a.path("cache").unwrap_or_else(default_cache);
    let esp = match a.path("esp-image") {
        Some(p) => Box::new(Image(p)) as Box<dyn EspOpener>,
        None => running_esp()?,
    };
    let test_vm = a.flag("test-vm");
    let link = |staged: &Path, to: &Path| kc::link_collection(&cache, &assets, Some(staged), test_vm, to);
    let store = a.path("store").unwrap_or_else(|| Paths::new("/").drivers_store());
    let env = Env { esp: &*esp, key: anathema_update::embedded_key(), online: &fetch_list, link: &link, store: &store, root: Path::new("/"), features_owner_ok: &anathema_update::app::root_only };
    apply(&env, &out, a.flag("allow-new-build"))
}

fn refused<T>(text: impl Into<String>) -> Result<T> {
    fail("refused", text, "nothing was changed; add the drivers again in the Anathema app")
}

fn need(root: &Root, path: &str) -> Result<Vec<u8>> {
    match read_if(root, path).map_err(|e| anyhow!(e))? {
        Some(b) => Ok(b),
        None => refused(format!("{path} is missing")),
    }
}

/// A signed manifest and list of withdrawn updates, both checked.
struct Checked {
    manifest: Manifest,
    list: revoked::List,
    /// The manifest and its signature as they were checked.
    bytes: Signed,
}

fn signed(root: &Root, dir: &str, key: &VerifyingKey) -> Result<Checked> {
    let [m, m_sig, list, list_sig] = SIGNED.map(|n| need(root, &format!("{dir}/{n}")));
    let (m, m_sig, list, list_sig) = (m?, m_sig?, list?, list_sig?);
    for (name, bytes, sig) in [(SIGNED[0], &m, &m_sig), (SIGNED[2], &list, &list_sig)] {
        if let Err(e) = manifest::verify_signature(bytes, sig, key) {
            return refused(format!("{dir}/{name}: {e}"));
        }
    }
    match (manifest::parse(&m), revoked::parse(&list)) {
        (Ok(manifest), Ok(list)) => Ok(Checked { manifest, list, bytes: (m, m_sig) }),
        (Err(e), _) | (_, Err(e)) => refused(format!("{dir}: {e}")),
    }
}

/// The same switches the helper asks before it adds drivers or asks for a build.
fn need_on(env: &Env, key: &str) -> Result<()> {
    if feature_on(&Paths::new(env.root), env.features_owner_ok, key) {
        return Ok(());
    }
    fail("off", NOT_ON, format!("nothing was changed; {key} is not true in /Library/Anathema/features.json"))
}

/// A new macOS build asked for is checked, and then refused: replacing the system is not written yet.
fn refuse_new_build(env: &Env, root: &Root, allow: bool) -> Result<()> {
    let Some(txt) = read_if(root, WANTED_BUILD).map_err(|e| anyhow!(e))? else { return Ok(()) };
    need_on(env, "EnableMacOSBuildUpdates")?;
    let m = signed(root, WANTED_DIR, &env.key)?.manifest;
    let want = String::from_utf8_lossy(&txt).trim().to_string();
    if m.macos.as_ref().is_none_or(|mac| mac.build != want) {
        return refused(format!("{WANTED_BUILD} asks for {want:?}, which the signed manifest does not name"));
    }
    if !allow {
        return fail("new-build", format!("updating to macOS build {want} is not enabled"), "cancel the new macOS build in the Anathema app");
    }
    fail("new-build", format!("updating to macOS build {want} is not supported yet"), "cancel the new macOS build in the Anathema app")
}

/// The signed drivers on the ESP.
struct Staged {
    version: String,
    min_from: Option<String>,
    list: revoked::List,
    drivers: Vec<Driver>,
}

fn restart_first(fs: &fatfs::FileSystem<Box<dyn Dev>>) -> Result<()> {
    if exists(&fs.root_dir(), PENDING).map_err(|e| anyhow!(e))? {
        return fail("pending", "restart your Mac before adding drivers", "nothing was changed; a system update is waiting for a restart");
    }
    Ok(())
}

/// None when nothing is staged.
fn read_staged(env: &Env, allow_new_build: bool) -> Result<Option<Staged>> {
    let fs = open_fs(env.esp).map_err(|e| anyhow!(e))?;
    restart_first(&fs)?;
    let root = fs.root_dir();
    refuse_new_build(env, &root, allow_new_build)?;
    let mut names: Vec<String> = files_in(&root, DRIVERS_DIR).map_err(|e| anyhow!(e))?;
    names.retain(|n| n.to_ascii_lowercase().ends_with(".tar"));
    names.sort();
    if names.is_empty() {
        return Ok(None);
    }
    // only staged drivers: the stored ones were added already, and have to survive a system update
    need_on(env, "EnableDriverUpdates")?;
    let Checked { manifest: m, list, bytes: signed } = signed(&root, DRIVERS_DIR, &env.key)?;
    if m.kind.as_deref() != Some("drivers") {
        return refused("the signed manifest is not a drivers update");
    }
    let mut drivers = Vec::new();
    for name in names {
        let Some(f) = m.files.iter().find(|f| f.name == name) else {
            return refused(format!("{name} is not part of this drivers update"));
        };
        let bytes = need(&root, &format!("{DRIVERS_DIR}/{name}"))?;
        if bytes.len() as u64 != f.size || sha_hex(&bytes) != f.sha256 {
            return refused(format!("{name} does not match the signed manifest"));
        }
        drivers.push(Driver { name, version: m.version.clone(), signed: signed.clone(), bytes });
    }
    Ok(Some(Staged { version: m.version, min_from: m.min_from, list, drivers }))
}

/// The drivers applied before that are kexts of ours, and the newest signed version there.
fn read_store(env: &Env) -> Result<(BTreeMap<String, Driver>, Option<String>)> {
    let (mut drivers, newest) = store::read(env.store, &env.key, &mut |w| ev::warn(w)).map_err(|e| anyhow!(e))?;
    drivers.retain(|name, _| {
        let ours = is_ours(name);
        if !ours {
            ev::warn(format!("stored driver {name} was dropped: it is not one of Anathema's kexts"));
        }
        ours
    });
    Ok((drivers, newest))
}

/// The store becomes exactly what was just linked.
fn save_store(store: &Path, drivers: &BTreeMap<String, Driver>) -> Result<()> {
    let make = |dir: &Path| -> Result<()> {
        if !dir.is_dir() {
            fs::create_dir_all(dir)?;
            #[cfg(unix)]
            fs::set_permissions(dir, std::os::unix::fs::PermissionsExt::from_mode(0o755))?;
        }
        Ok(())
    };
    make(store)?;
    let mut keep = BTreeSet::new();
    for d in drivers.values() {
        let dir = store.join(store::folder_name(d));
        make(&dir)?;
        for (name, bytes) in [(SIGNED[0], &d.signed.0), (SIGNED[1], &d.signed.1), (d.name.as_str(), &d.bytes)] {
            write_atomic(&dir.join(name), bytes, 0o644)?;
        }
        keep.insert(dir.join(&d.name));
    }
    for dir in store::folders(store).map_err(|e| anyhow!(e))? {
        if !keep.iter().any(|k| k.parent() == Some(&*dir)) {
            fs::remove_dir_all(&dir)?;
            continue;
        }
        for e in fs::read_dir(&dir)? {
            let p = e?.path();
            if p.to_string_lossy().ends_with(".kext.tar") && !keep.contains(&p) {
                fs::remove_file(&p)?;
            }
        }
    }
    Ok(())
}

/// The list of withdrawn updates on the release, if it can be fetched and verifies.
fn current_list(env: &Env) -> Option<revoked::List> {
    match (env.online)() {
        Ok((bytes, sig)) => match manifest::verify_signature(&bytes, &sig, &env.key).and_then(|_| revoked::parse(&bytes)) {
            Ok(list) => return Some(list),
            Err(e) => ev::warn(format!("the current list of withdrawn updates was ignored ({e})")),
        },
        Err(e) => ev::warn(format!("could not fetch the current list of withdrawn updates ({e:#})")),
    }
    None
}

/// Whether the list on the ESP or the current one withdraws `version`.
fn withdrawn(esp: Option<&revoked::List>, online: Option<&revoked::List>, version: &str) -> bool {
    [esp, online].into_iter().flatten().any(|l| l.withdraws(Channel::Drivers, version))
}

fn refuse_withdrawn(version: &str) -> Result<()> {
    fail("withdrawn", format!("drivers {version} were withdrawn"), "nothing was changed; remove them in the Anathema app")
}

/// A kext the core itself links.
fn is_ours(tar_name: &str) -> bool {
    let mut ours = kc::FIXED_KEXTS.into_iter().chain(kc::OPTIONAL_KEXTS.iter().map(|(k, _)| *k));
    ours.any(|k| tar_name.strip_suffix(".tar") == Some(k))
}

/// Unpacks `<name>.kext.tar` from the checked bytes into `into`: plain files and folders under `<name>.kext`, for a
/// kext of ours, nothing else.
fn unpack(tar_name: &str, bytes: &[u8], into: &Path) -> Result<()> {
    let Some(kext) = tar_name.strip_suffix(".tar").filter(|_| is_ours(tar_name)) else {
        return refused(format!("{tar_name} is not one of Anathema's kexts"));
    };
    let mut archive = tar::Archive::new(bytes);
    for entry in archive.entries().with_context(|| format!("reading {tar_name}"))? {
        let mut entry = entry.with_context(|| format!("reading {tar_name}"))?;
        let kind = entry.header().entry_type();
        let Ok(path) = String::from_utf8(entry.path_bytes().into_owned()) else {
            return refused(format!("{tar_name} has a name that is not text"));
        };
        let path = if kind.is_dir() { path.trim_end_matches('/') } else { &path };
        let parts: Vec<&str> = path.split('/').collect();
        let plain = |p: &&str| !p.is_empty() && *p != "." && *p != ".." && !p.contains(['\\', ':', '\0']);
        if !(kind.is_dir() || kind.is_file()) || !parts.iter().all(plain) || parts[0] != kext {
            return refused(format!("{tar_name} has an entry that is not allowed: {path:?}"));
        }
        let to = parts.iter().fold(into.to_path_buf(), |p, part| p.join(part));
        if kind.is_dir() {
            fs::create_dir_all(&to)?;
        } else {
            fs::create_dir_all(to.parent().context("no parent folder")?)?;
            // never over an earlier entry
            let mut out = fs::OpenOptions::new().write(true).create_new(true).open(&to).with_context(|| format!("{tar_name}: {path}"))?;
            std::io::copy(&mut entry, &mut out).with_context(|| format!("{tar_name}: {path}"))?;
        }
    }
    if !into.join(kext).join("Contents/Info.plist").is_file() {
        return refused(format!("{tar_name} has no {kext}/Contents/Info.plist"));
    }
    Ok(())
}

/// Replaces the files under `anathema/`, keeping what was there in `anathema/prev/`. A failure puts it all back.
fn put(esp: &dyn EspOpener, new: &[(&str, Vec<u8>)]) -> Result<()> {
    let fs = open_fs(esp).map_err(|e| anyhow!(e))?;
    // one may have been applied while the kernel was linking
    restart_first(&fs)?;
    // what is there now, kept in memory
    let mut before: Vec<(String, Option<Vec<u8>>)> = Vec::new();
    for dir in ["anathema", PREV_DIR] {
        for (name, _) in new {
            let path = format!("{dir}/{name}");
            let bytes = read_if(&fs.root_dir(), &path).map_err(|e| anyhow!(e))?;
            if bytes.is_none() && dir == "anathema" {
                return fail("esp", format!("the boot partition has no {path}"), "this is not an installed Anathema");
            }
            before.push((path, bytes));
        }
    }
    let size = |dir: &str| before.iter().filter(|(p, _)| p.starts_with(dir)).filter_map(|(_, b)| b.as_ref()).map(|b| b.len() as u64).sum::<u64>();
    let st = fs.stats()?;
    let free = st.free_clusters() as u64 * st.cluster_size() as u64 + size(PREV_DIR);
    if free < new.iter().map(|(_, b)| b.len() as u64).sum::<u64>() + (1 << 20) {
        return fail("space", "there is not enough free space on the boot partition", "nothing was changed");
    }

    let write = || -> Result<(), String> {
        let root = fs.root_dir();
        root.create_dir(PREV_DIR).map_err(|e| format!("create {PREV_DIR}: {e}"))?;
        for (name, _) in new {
            remove_if(&root, &format!("{PREV_DIR}/{name}"))?;
        }
        for (name, bytes) in new {
            let to = format!("anathema/{name}");
            write_new(&root, &to, bytes)?;
            if sha_of_esp_file(&root, &format!("{to}.new"))? != sha_hex(bytes) {
                return Err(format!("{to} did not read back correctly"));
            }
        }
        // both are written before the first one moves
        for (name, _) in new {
            let to = format!("anathema/{name}");
            root.rename(&to, &root, &format!("{PREV_DIR}/{name}")).map_err(|e| format!("rename {to}: {e}"))?;
            root.rename(&format!("{to}.new"), &root, &to).map_err(|e| format!("rename {to}.new: {e}"))?;
        }
        Ok(())
    };
    let r = write();
    let r = match r {
        Ok(()) => fs.unmount().map_err(|e| e.to_string()),
        Err(e) => {
            drop(fs);
            Err(e)
        }
    };
    // read everything back through a fresh mount
    let r = r.and_then(|_| {
        let fs = open_fs(esp)?;
        let root = fs.root_dir();
        for (name, bytes) in new {
            let to = format!("anathema/{name}");
            if !exists(&root, &to)? || sha_of_esp_file(&root, &to)? != sha_hex(bytes) {
                return Err(format!("{to} did not read back correctly"));
            }
        }
        Ok(())
    });
    match r {
        Ok(()) => Ok(()),
        Err(e) => match restore(esp, &before) {
            Ok(()) => fail("write", format!("could not write the boot partition: {e}"), "the earlier files were put back"),
            Err(re) => fail("write", format!("could not write the boot partition: {e}; putting it back failed too: {re}"), "do not restart; restore anathema/prev with the USB stick"),
        },
    }
}

/// The kernel on the ESP has the drivers again.
fn clear_held(root: &Path) -> Result<(), String> {
    let paths = Paths::new(root);
    let Ok(mut install) = read_install(&paths) else { return Ok(()) };
    if install.get(KERNEL_HELD).is_some() {
        set_kernel_held(&mut install, None);
        write_install(&paths, &install)?;
    }
    Ok(())
}

/// The staged folder goes once its drivers are in. A failure here only leaves files behind.
fn clear_staged(esp: &dyn EspOpener) -> Result<(), String> {
    let fs = open_fs(esp)?;
    let root = fs.root_dir();
    remove_staged(&root)?;
    root.remove(DRIVERS_DIR).map_err(|e| format!("remove {DRIVERS_DIR}: {e}"))?;
    drop(root);
    fs.unmount().map_err(|e| e.to_string())
}

fn apply(env: &Env, out: &Path, allow_new_build: bool) -> Result<()> {
    ev::step("verify", "Checking the drivers");
    let staged = read_staged(env, allow_new_build)?;
    let online = current_list(env);
    let esp_list = staged.as_ref().map(|s| &s.list);
    if online.is_none() {
        ev::warn(if staged.is_some() { "using the list on the boot partition" } else { "the added drivers were not checked for withdrawal" });
    }
    if let Some(s) = &staged {
        if withdrawn(esp_list, online.as_ref(), &s.version) {
            return refuse_withdrawn(&s.version);
        }
    }
    let (mut drivers, newest) = read_store(env)?;
    if staged.is_none() && drivers.is_empty() {
        return fail("no-drivers", "there are no added drivers", "add them in the Anathema app first");
    }
    // drivers versions are their own line, compared with what was added before, as the companion does
    if let (Some(s), Some(n)) = (&staged, &newest) {
        if manifest::parse_version(&s.version) < manifest::parse_version(n) {
            return refused(format!("drivers {} are older than the {n} already added", s.version));
        }
        if let Some(min) = &s.min_from {
            if !manifest::at_least(n, min).map_err(|e| anyhow!(e))? {
                return refused(format!("drivers {} need {min} or newer added first", s.version));
            }
        }
    }
    // equal is fine: the helper raised the mark to this version when it staged it. The stored ones may be older.
    let paths = Paths::new(env.root);
    let mark = drivers_mark(&paths).map_err(|e| anyhow!(e))?;
    if let (Some(s), Some(m)) = (&staged, &mark) {
        if manifest::is_newer(m, &s.version).map_err(|e| anyhow!(e))? {
            return refused(format!("drivers {} are older than {m}, which was added before", s.version));
        }
    }
    drivers.retain(|name, d| {
        let gone = withdrawn(esp_list, online.as_ref(), &d.version);
        if gone {
            ev::warn(format!("{} {} was withdrawn, going back to the one Anathema came with", name.trim_end_matches(".tar"), d.version));
        }
        !gone
    });
    let (list, added) = match staged {
        Some(s) => (Some(s.list), Some(s.drivers)),
        None => (None, None),
    };
    let version = added.iter().flatten().next().map(|d| d.version.clone());
    let was_staged = added.is_some();
    drivers.extend(added.into_iter().flatten().map(|d| (d.name.clone(), d)));

    let work = out.join("update");
    let _ = fs::remove_dir_all(&work);
    let kexts = work.join("kexts");
    fs::create_dir_all(&kexts)?;
    for (name, d) in &drivers {
        unpack(name, &d.bytes, &kexts)?;
        ev::log(format!("driver update {}: {}", d.version, name.trim_end_matches(".tar")));
    }

    ev::step("kernel", "Preparing the kernel");
    let linked = work.join("kernel");
    (env.link)(&kexts, &linked)?;
    let mut new = Vec::new();
    for name in WRITTEN {
        new.push((name, fs::read(linked.join(name)).with_context(|| format!("reading the linked {name}"))?));
    }

    ev::step("write", "Writing the boot partition");
    let online = current_list(env);
    if let Some(d) = drivers.values().find(|d| withdrawn(list.as_ref(), online.as_ref(), &d.version)) {
        return refuse_withdrawn(&d.version);
    }
    // raised before the first write, as the helper does. It stays if the write fails: the same version is still accepted.
    if let Some(v) = version.filter(|v| mark.as_ref() != Some(v)) {
        set_drivers_mark(&paths, Some(&v)).map_err(|e| anyhow!(e))?;
    }
    put(env.esp, &new)?;
    if let Err(e) = clear_held(env.root) {
        ev::warn(format!("install.json still says the kernel is old: {e}"));
    }
    // only now, with the new files read back; the staged folder stays when this fails, so update can run again
    match save_store(env.store, &drivers) {
        Ok(()) if was_staged => {
            if let Err(e) = clear_staged(env.esp) {
                ev::warn(format!("the drivers are in, but their files could not be removed: {e}"));
            }
        }
        Ok(()) => {}
        Err(e) => ev::warn(format!("the drivers are in, but they could not be kept for the next update: {e:#}")),
    }
    let _ = fs::remove_dir_all(&work);
    Ok(())
}

#[cfg(test)]
#[path = "../../anathema-update/tests/common/mod.rs"]
mod common;

#[cfg(test)]
mod tests {
    use super::common::{key, make_image, manifest_json, revoked_all, sign_b64, snapshot, standard_files, standard_update, write_update, Env as Mac, Mem, Opener, UpFile};
    use anathema_update::updater::{Outcome, Updater};
    use super::*;
    use crate::Fail;
    use serde_json::json;
    use std::cell::{Cell, RefCell};
    use std::collections::BTreeMap;

    const ACCEL: &str = "AnathemaAccel.kext.tar";

    /// A tar of (path, type, contents), names written as given (the builder would refuse the bad ones).
    fn tar_of(entries: &[(&str, tar::EntryType, &[u8])]) -> Vec<u8> {
        let mut b = tar::Builder::new(Vec::new());
        for (path, kind, data) in entries {
            let mut h = tar::Header::new_ustar();
            h.as_old_mut().name[..path.len()].copy_from_slice(path.as_bytes());
            h.set_entry_type(*kind);
            h.set_mode(0o644);
            h.set_size(data.len() as u64);
            if *kind == tar::EntryType::Symlink {
                h.set_link_name("/etc/passwd").unwrap();
            }
            h.set_cksum();
            b.append(&h, *data).unwrap();
        }
        b.into_inner().unwrap()
    }

    fn kext_tar(kext: &str) -> Vec<u8> {
        kext_tar_with(kext, b"code")
    }

    fn kext_tar_with(kext: &str, code: &[u8]) -> Vec<u8> {
        tar_of(&[
            (&format!("{kext}/"), tar::EntryType::Directory, b""),
            (&format!("{kext}/Contents/Info.plist"), tar::EntryType::Regular, b"plist"),
            (&format!("{kext}/Contents/MacOS/bin"), tar::EntryType::Regular, code),
        ])
    }

    fn manifest_of(version: &str, tars: &[(&str, &[u8])]) -> Vec<u8> {
        let files: Vec<_> = tars
            .iter()
            .map(|(n, d)| {
                json!({"name":n,"target":format!("esp:anathema/drivers/{n}"),"component":"kexts","sha256":sha_hex(d),"size":d.len(),
                    "match":{"acpi":["PNP0C50"]}})
            })
            .collect();
        serde_json::to_vec(&json!({"format":1,"kind":"drivers","version":version,"files":files})).unwrap()
    }

    /// The staged folder as the companion leaves it: what is listed, what is there, and the list of withdrawn versions.
    fn folder(listed: &[(&str, &[u8])], present: &[(&str, &[u8])], withdrawn: &[&str]) -> BTreeMap<String, Vec<u8>> {
        folder_of("1.2.0", listed, present, withdrawn)
    }

    fn folder_of(version: &str, listed: &[(&str, &[u8])], present: &[(&str, &[u8])], withdrawn: &[&str]) -> BTreeMap<String, Vec<u8>> {
        let m = manifest_of(version, listed);
        let list = revoked_all(2, &[], &[], withdrawn);
        let mut files = BTreeMap::from([
            ("manifest.json.sig".to_string(), sign_b64(&m).into_bytes()),
            ("manifest.json".to_string(), m),
            ("revoked.json.sig".to_string(), sign_b64(&list).into_bytes()),
            ("revoked.json".to_string(), list),
        ]);
        files.extend(present.iter().map(|(n, d)| (n.to_string(), d.to_vec())));
        files
    }

    fn image(folder: &BTreeMap<String, Vec<u8>>, extra: &[(&str, &[u8])]) -> Mem {
        let base = standard_files();
        let paths: Vec<String> = folder.keys().map(|n| format!("{DRIVERS_DIR}/{n}")).collect();
        let mut files: Vec<(&str, &[u8])> = base.iter().map(|(p, d)| (*p, d.as_slice())).collect();
        files.extend(paths.iter().map(String::as_str).zip(folder.values().map(Vec::as_slice)));
        files.extend(extra);
        make_image(36, &files)
    }

    fn good() -> Mem {
        let tar = kext_tar("AnathemaAccel.kext");
        image(&folder(&[(ACCEL, &tar)], &[(ACCEL, &tar)], &[]), &[])
    }

    fn offline() -> Result<Signed> {
        Err(anyhow!("no network"))
    }

    fn online(withdrawn: &[&str]) -> impl Fn() -> Result<Signed> {
        let list = revoked_all(3, &[], &[], withdrawn);
        move || Ok((list.clone(), sign_b64(&list).into_bytes()))
    }

    const BOTH_ON: &str = r#"{"EnableDriverUpdates":true,"EnableMacOSBuildUpdates":true}"#;

    fn switches(root: &Path, text: &str) {
        let p = Paths::new(root).features();
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(&p, text).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&p, fs::Permissions::from_mode(0o644)).unwrap();
        }
    }

    /// The update on a Mac whose root is `root`, which keeps its switches and mark from one call to the next.
    fn apply_on(root: &Path, mem: &Mem, owner_ok: &dyn Fn(u32) -> bool) -> Result<()> {
        let out = tempfile::tempdir().unwrap();
        let link = |_: &Path, to: &Path| {
            fs::create_dir_all(to)?;
            fs::write(to.join("xkernel"), vec![21u8; 6000])?;
            fs::write(to.join("xkc.bin"), vec![22u8; 11000])?;
            Ok(())
        };
        let esp = Opener::new(mem.clone());
        let store = Paths::new(root).drivers_store();
        let env = Env { esp: &esp, key: key().verifying_key(), online: &offline, link: &link, store: &store, root, features_owner_ok: owner_ok };
        apply(&env, out.path(), false)
    }

    fn versioned(version: &str) -> Mem {
        let tar = kext_tar("AnathemaAccel.kext");
        image(&folder_of(version, &[(ACCEL, &tar)], &[(ACCEL, &tar)], &[]), &[])
    }

    fn unwritten(root: &Path, mem: Mem, owner_ok: &dyn Fn(u32) -> bool, want: &str) {
        let before = mem.data.lock().unwrap().clone();
        let r = apply_on(root, &mem, owner_ok);
        assert_eq!(code(&r), want, "{r:?}");
        assert!(*mem.data.lock().unwrap() == before);
    }

    #[test]
    fn the_switches_gate_what_was_staged_and_not_the_store() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path();
        unwritten(root, good(), &|_| true, "off");
        for text in [r#"{"EnableDriverUpdates":false}"#, r#"{"EnableDriverUpdates":"true"}"#, r#"{"EnableMacOSBuildUpdates":true}"#] {
            switches(root, text);
            unwritten(root, good(), &|_| true, "off");
        }
        switches(root, BOTH_ON);
        // who owns the file is only checked where files have owners
        #[cfg(unix)]
        unwritten(root, good(), &|_| false, "off");
        assert!(!Paths::new(root).drivers_highwater().exists());

        // a wanted build asks its own switch
        switches(root, r#"{"EnableDriverUpdates":true}"#);
        let tar = kext_tar("AnathemaAccel.kext");
        let wanted = image(&folder(&[(ACCEL, &tar)], &[(ACCEL, &tar)], &[]), &[("anathema/wanted-build.txt", b"26E1\n")]);
        unwritten(root, wanted, &|_| true, "off");

        apply_on(root, &good(), &|_| true).unwrap();
        fs::remove_file(Paths::new(root).features()).unwrap();
        let plain = make_image(36, &standard_files().iter().map(|(p, d)| (*p, d.as_slice())).collect::<Vec<_>>());
        apply_on(root, &plain, &|_| true).unwrap();
        assert_eq!(snapshot(&plain)["anathema/xkc.bin"], vec![22u8; 11000]);
    }

    #[test]
    fn the_high_water_mark_refuses_older_drivers_and_advances() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path();
        switches(root, BOTH_ON);
        let paths = Paths::new(root);
        let mark = || drivers_mark(&paths).unwrap();
        // raised by the helper and removed again: the store is empty, the mark still counts
        set_drivers_mark(&paths, Some("1.2.0")).unwrap();
        unwritten(root, versioned("1.1.9"), &|_| true, "refused");
        assert_eq!(mark().as_deref(), Some("1.2.0"));
        // the version the helper just staged
        apply_on(root, &versioned("1.2.0"), &|_| true).unwrap();
        apply_on(root, &versioned("1.3.0"), &|_| true).unwrap();
        assert_eq!(mark().as_deref(), Some("1.3.0"));
        fs::remove_dir_all(paths.drivers_store()).unwrap();
        unwritten(root, versioned("1.2.0"), &|_| true, "refused");
        fs::write(paths.drivers_highwater(), "junk\n").unwrap();
        let mem = versioned("9.0.0");
        let before = mem.data.lock().unwrap().clone();
        assert!(apply_on(root, &mem, &|_| true).is_err());
        assert!(*mem.data.lock().unwrap() == before);
    }

    /// What the linker was given: folder name and its program.
    type Linked = BTreeMap<String, Vec<u8>>;

    fn link_with(esp: &dyn EspOpener, fetch: &dyn Fn() -> Result<Signed>, allow: bool, store: &Path, during: &dyn Fn()) -> (Result<()>, Linked) {
        let out = tempfile::tempdir().unwrap();
        let seen = RefCell::new(Linked::new());
        let link = |staged: &Path, to: &Path| {
            for e in fs::read_dir(staged)? {
                let e = e?;
                seen.borrow_mut().insert(e.file_name().to_string_lossy().into_owned(), fs::read(e.path().join("Contents/MacOS/bin"))?);
            }
            during();
            fs::create_dir_all(to)?;
            fs::write(to.join("xkernel"), vec![21u8; 6000])?;
            fs::write(to.join("xkc.bin"), vec![22u8; 11000])?;
            Ok(())
        };
        switches(out.path(), BOTH_ON);
        let env = Env { esp, key: key().verifying_key(), online: fetch, link: &link, store, root: out.path(), features_owner_ok: &|_| true };
        let r = apply(&env, out.path(), allow);
        (r, seen.into_inner())
    }

    fn run_on(esp: &dyn EspOpener, fetch: &dyn Fn() -> Result<Signed>, allow: bool) -> Result<()> {
        let store = tempfile::tempdir().unwrap();
        link_with(esp, fetch, allow, store.path(), &|| ()).0
    }

    /// One update of `version` with these (kext, program) drivers, on a fresh ESP, against `store`.
    fn update(store: &Path, version: &str, drivers: &[(&str, &[u8])], withdrawn: &[&str]) -> (Result<()>, Linked) {
        let tars: Vec<(String, Vec<u8>)> = drivers.iter().map(|(k, code)| (format!("{k}.tar"), kext_tar_with(k, code))).collect();
        let tars: Vec<(&str, &[u8])> = tars.iter().map(|(n, d)| (n.as_str(), d.as_slice())).collect();
        let mem = image(&folder_of(version, &tars, &tars, withdrawn), &[]);
        link_with(&Opener::new(mem), &offline, false, store, &|| ())
    }

    /// path under the store -> contents
    fn stored(store: &Path) -> BTreeMap<String, Vec<u8>> {
        let mut out = BTreeMap::new();
        for dir in fs::read_dir(store).into_iter().flatten() {
            let dir = dir.unwrap().path();
            for f in fs::read_dir(&dir).unwrap() {
                let f = f.unwrap().path();
                let version = dir.file_name().unwrap().to_string_lossy().split('-').next().unwrap().to_string();
                out.insert(format!("{version}/{}", f.file_name().unwrap().to_string_lossy()), fs::read(&f).unwrap());
            }
        }
        out
    }

    fn tars(store: &Path) -> Vec<String> {
        stored(store).into_keys().filter(|p| p.ends_with(".tar")).collect()
    }

    fn linked(of: &[(&str, &[u8])]) -> Linked {
        of.iter().map(|(k, c)| (k.to_string(), c.to_vec())).collect()
    }

    fn code(r: &Result<()>) -> &'static str {
        r.as_ref().err().and_then(|e| e.downcast_ref::<Fail>()).map_or("", |f| f.code)
    }

    /// Runs the update on `mem`, which must refuse it without writing one byte.
    fn refuses(mem: Mem, fetch: &dyn Fn() -> Result<Signed>, want: &str, text: &str) {
        let before = mem.data.lock().unwrap().clone();
        let opener = Opener::new(mem.clone());
        let r = run_on(&opener, fetch, false);
        assert_eq!(code(&r), want, "{r:?}");
        assert!(r.unwrap_err().to_string().contains(text), "{text}");
        assert_eq!(opener.writes.load(std::sync::atomic::Ordering::SeqCst), 0);
        assert!(*mem.data.lock().unwrap() == before);
    }

    fn check_updated(before: BTreeMap<String, Vec<u8>>, after: BTreeMap<String, Vec<u8>>) {
        let mut want = before.clone();
        want.retain(|p, _| !p.starts_with("anathema/drivers/"));
        want.insert("anathema/prev/xkernel".into(), before["anathema/xkernel"].clone());
        want.insert("anathema/prev/xkc.bin".into(), before["anathema/xkc.bin"].clone());
        want.insert("anathema/xkernel".into(), vec![21u8; 6000]);
        want.insert("anathema/xkc.bin".into(), vec![22u8; 11000]);
        // the whole tree: nothing outside anathema/ changed, and neither did xargs.txt
        assert_eq!(after, want);
    }

    #[test]
    fn a_good_update_writes_the_two_files_and_keeps_the_previous_ones() {
        let mem = good();
        let before = snapshot(&mem);
        run_on(&Opener::new(mem.clone()), &online(&["1.1.0"]), false).unwrap();
        check_updated(before, snapshot(&mem));
    }

    #[test]
    fn offline_uses_the_list_on_the_esp() {
        let mem = good();
        let before = snapshot(&mem);
        run_on(&Opener::new(mem.clone()), &offline, false).unwrap();
        check_updated(before, snapshot(&mem));
        let tar = kext_tar("AnathemaAccel.kext");
        refuses(image(&folder(&[(ACCEL, &tar)], &[(ACCEL, &tar)], &["1.2.0"]), &[]), &offline, "withdrawn", "withdrawn");
    }

    #[test]
    fn an_image_file_is_updated() {
        let mem = good();
        let before = snapshot(&mem);
        let file = tempfile::NamedTempFile::new().unwrap();
        fs::write(file.path(), &*mem.data.lock().unwrap()).unwrap();
        run_on(&Image(file.path().into()), &offline, false).unwrap();
        check_updated(before, snapshot(&Mem::new(fs::read(file.path()).unwrap())));
    }

    #[test]
    fn a_bad_signature_is_refused() {
        let tar = kext_tar("AnathemaAccel.kext");
        for name in ["manifest.json", "revoked.json"] {
            let mut f = folder(&[(ACCEL, &tar)], &[(ACCEL, &tar)], &[]);
            f.get_mut(name).unwrap().push(b' ');
            refuses(image(&f, &[]), &offline, "refused", "signature");
        }
    }

    #[test]
    fn unlisted_and_modified_tars_are_refused() {
        let tar = kext_tar("AnathemaAccel.kext");
        let mut other = tar.clone();
        other[600] ^= 1;
        let unlisted = folder(&[(ACCEL, &tar)], &[(ACCEL, &tar), ("AnathemaHDA.kext.tar", &tar)], &[]);
        refuses(image(&unlisted, &[]), &offline, "refused", "is not part of");
        refuses(image(&folder(&[(ACCEL, &tar)], &[(ACCEL, &other)], &[]), &[]), &offline, "refused", "does not match");
        refuses(image(&folder(&[(ACCEL, &tar)], &[], &[]), &[]), &offline, "no-drivers", "no added drivers");
    }

    #[test]
    fn a_withdrawn_version_is_refused() {
        let tar = kext_tar("AnathemaAccel.kext");
        refuses(image(&folder(&[(ACCEL, &tar)], &[(ACCEL, &tar)], &["1.2.0"]), &[]), &online(&[]), "withdrawn", "withdrawn");
        refuses(good(), &online(&["1.2.0"]), "withdrawn", "withdrawn");
    }

    #[test]
    fn a_version_withdrawn_while_linking_is_not_written() {
        let calls = Cell::new(0);
        let later = || {
            calls.set(calls.get() + 1);
            online(if calls.get() == 1 { &[] } else { &["1.2.0"] })()
        };
        refuses(good(), &later, "withdrawn", "withdrawn");
        assert_eq!(calls.get(), 2);
    }

    #[test]
    fn a_fetched_list_with_a_bad_signature_is_ignored() {
        let list = revoked_all(3, &[], &[], &["1.2.0"]);
        let forged = || Ok((list.clone(), sign_b64(b"other").into_bytes()));
        run_on(&Opener::new(good()), &forged, false).unwrap();
    }

    #[test]
    fn links_dot_dot_and_unknown_kexts_are_refused() {
        use tar::EntryType::{Link, Regular, Symlink};
        let k = "AnathemaAccel.kext";
        for (path, kind) in [
            (format!("{k}/Contents/link"), Symlink),
            (format!("{k}/Contents/hard"), Link),
            (format!("{k}/../../escape"), Regular),
            (format!("/{k}/Contents/abs"), Regular),
            ("Other.kext/Contents/Info.plist".to_string(), Regular),
        ] {
            let tar = tar_of(&[(&format!("{k}/Contents/Info.plist"), Regular, b"p"), (&path, kind, b"")]);
            refuses(image(&folder(&[(ACCEL, &tar)], &[(ACCEL, &tar)], &[]), &[]), &offline, "refused", "not allowed");
        }
        let name = "Evil.kext.tar";
        let tar = kext_tar("Evil.kext");
        refuses(image(&folder(&[(name, &tar)], &[(name, &tar)], &[]), &[]), &offline, "refused", "not one of Anathema's");
    }

    #[test]
    fn a_wanted_build_is_refused() {
        let m = serde_json::to_vec(&json!({"format":1,"version":"2.0.0","macos":{"version":"27.4","build":"26E1"},
            "files":[{"name":"a","target":"esp:anathema/a","sha256":sha_hex(b"a"),"size":1,"component":"other"}]}))
        .unwrap();
        let list = revoked_all(1, &[], &[], &[]);
        let (m_sig, list_sig) = (sign_b64(&m), sign_b64(&list));
        let tar = kext_tar("AnathemaAccel.kext");
        let f = folder(&[(ACCEL, &tar)], &[(ACCEL, &tar)], &[]);
        let wanted = |txt: &'static [u8]| {
            image(&f, &[
                ("anathema/wanted-build.txt", txt),
                ("anathema/wanted/manifest.json", &m),
                ("anathema/wanted/manifest.json.sig", m_sig.as_bytes()),
                ("anathema/wanted/revoked.json", &list),
                ("anathema/wanted/revoked.json.sig", list_sig.as_bytes()),
            ])
        };
        refuses(wanted(b"26E1\n"), &offline, "new-build", "not enabled");
        refuses(wanted(b"26Z9\n"), &offline, "refused", "does not name");
        let r = run_on(&Opener::new(wanted(b"26E1\n")), &offline, true);
        assert!(r.unwrap_err().to_string().contains("not supported yet"));
    }

    #[test]
    fn the_store_alone_is_relinked_and_a_withdrawn_driver_removed() {
        let d = tempfile::tempdir().unwrap();
        update(d.path(), "1.0.0", &[(A, b"a")], &[]).0.unwrap();
        update(d.path(), "1.1.0", &[(H, b"h")], &[]).0.unwrap();
        let relink = |fetch: &dyn Fn() -> Result<Signed>| {
            let mem = make_image(36, &standard_files().iter().map(|(p, d)| (*p, d.as_slice())).collect::<Vec<_>>());
            let (r, got) = link_with(&Opener::new(mem.clone()), fetch, false, d.path(), &|| ());
            r.map(|_| (got, snapshot(&mem)))
        };
        let (got, after) = relink(&offline).unwrap();
        assert_eq!(got, linked(&[(A, b"a"), (H, b"h")]));
        assert_eq!(after["anathema/xkc.bin"], vec![22u8; 11000]);
        assert!(!after.keys().any(|k| k.starts_with("anathema/drivers")));

        let (got, _) = relink(&online(&["1.1.0"])).unwrap();
        assert_eq!(got, linked(&[(A, b"a")]));
        assert_eq!(tars(d.path()), ["1.0.0/AnathemaAccel.kext.tar"]);
        // the last one withdrawn: the kernel goes back to the assets alone
        let (got, _) = relink(&online(&["1.0.0"])).unwrap();
        assert!(got.is_empty() && tars(d.path()).is_empty());
        assert_eq!(code(&relink(&offline).map(|_| ())), "no-drivers");
    }

    /// The system updater keeps the kernel; the relink after it starts from the assets and the store, not from
    /// anything that update brought or from the version install.json now records.
    #[test]
    fn a_relink_after_a_held_system_update() {
        let mac = Mac::new();
        let store = Paths::new(mac.root()).drivers_store();
        let mem = good();
        let esp = Opener::new(mem.clone());
        link_with(&esp, &offline, false, &store, &|| ()).0.unwrap();
        let kernel = snapshot(&mem)["anathema/xkc.bin"].clone();

        let files = standard_update();
        let mut files = files;
        files.push(UpFile { name: "xkernel", target: "esp:anathema/xkernel", component: "kernel", data: vec![33u8; 100] });
        let dir = mac.staged("0.2.0");
        write_update(&dir, &manifest_json("0.2.0", None, &files), &files);
        let mut u = Updater::new(mac.root(), key().verifying_key(), &esp);
        u.session = String::new();
        assert_eq!(u.apply(dir.to_str().unwrap()), Outcome::Done);
        assert_eq!(u.confirm(), Outcome::Done);
        assert_eq!(snapshot(&mem)["anathema/xkc.bin"], kernel);
        assert_eq!(mac.install()["system"], "0.2.0");
        assert_eq!(mac.install()[KERNEL_HELD], true);
        assert_eq!(mac.install()["held_driver"], "AnathemaAccel");

        let out = tempfile::tempdir().unwrap();
        let link = |_: &Path, to: &Path| {
            fs::create_dir_all(to)?;
            fs::write(to.join("xkernel"), vec![41u8; 100])?;
            fs::write(to.join("xkc.bin"), vec![42u8; 100])?;
            Ok(())
        };
        let env = Env { esp: &esp, key: key().verifying_key(), online: &offline, link: &link, store: &store, root: &mac.root(), features_owner_ok: &|_| true };
        apply(&env, out.path(), false).unwrap();
        let after = snapshot(&mem);
        assert_eq!((&after["anathema/xkc.bin"], &after["anathema/prev/xkc.bin"]), (&vec![42u8; 100], &kernel));
        assert_eq!(mac.install()["system"], "0.2.0");
        assert!(mac.install().get(KERNEL_HELD).is_none() && mac.install().get("held_driver").is_none());
    }

    const A: &str = "AnathemaAccel.kext";
    const H: &str = "AnathemaHDA.kext";
    const G: &str = "AnathemaGbE.kext";

    #[test]
    fn applied_drivers_are_stored_and_linked_again() {
        let d = tempfile::tempdir().unwrap();
        let store = d.path().join("Drivers");
        let (r, got) = update(&store, "1.0.0", &[(A, b"a1"), (H, b"h1")], &[]);
        r.unwrap();
        assert_eq!(got, linked(&[(A, b"a1"), (H, b"h1")]));
        assert_eq!(tars(&store), ["1.0.0/AnathemaAccel.kext.tar", "1.0.0/AnathemaHDA.kext.tar"]);
        assert!(stored(&store).contains_key("1.0.0/manifest.json") && stored(&store).contains_key("1.0.0/manifest.json.sig"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode(&store), 0o755);
            let folder = store::folders(&store).unwrap().remove(0);
            assert_eq!((mode(&folder), mode(&folder.join("manifest.json"))), (0o755, 0o644));
        }
        // the newly staged one wins over the stored one, the rest stays
        let (r, got) = update(&store, "1.1.0", &[(H, b"h2"), (G, b"g2")], &[]);
        r.unwrap();
        assert_eq!(got, linked(&[(A, b"a1"), (G, b"g2"), (H, b"h2")]));
        assert_eq!(tars(&store), ["1.0.0/AnathemaAccel.kext.tar", "1.1.0/AnathemaGbE.kext.tar", "1.1.0/AnathemaHDA.kext.tar"]);
    }

    #[test]
    fn withdrawn_and_tampered_stored_drivers_are_dropped() {
        let d = tempfile::tempdir().unwrap();
        let store = d.path();
        update(store, "1.0.0", &[(A, b"a1")], &[]).0.unwrap();
        update(store, "1.1.0", &[(H, b"h1")], &[]).0.unwrap();
        let (r, got) = update(store, "1.2.0", &[(G, b"g")], &["1.0.0"]);
        r.unwrap();
        assert_eq!(got, linked(&[(G, b"g"), (H, b"h1")]), "the asset copy of the withdrawn one");
        assert_eq!(tars(store), ["1.1.0/AnathemaHDA.kext.tar", "1.2.0/AnathemaGbE.kext.tar"]);

        let folders = store::folders(store).unwrap();
        fs::write(folders[0].join("AnathemaHDA.kext.tar"), kext_tar_with(H, b"evil")).unwrap();
        fs::write(folders[1].join("manifest.json.sig"), sign_b64(b"other")).unwrap();
        let (r, got) = update(store, "1.3.0", &[(A, b"a3")], &[]);
        r.unwrap();
        assert_eq!(got, linked(&[(A, b"a3")]));
        assert_eq!(tars(store), ["1.3.0/AnathemaAccel.kext.tar"]);
    }

    #[test]
    fn an_older_version_than_the_stored_one_is_refused() {
        let d = tempfile::tempdir().unwrap();
        update(d.path(), "1.1.0", &[(A, b"new")], &[]).0.unwrap();
        let before = stored(d.path());
        let (r, got) = update(d.path(), "1.0.9", &[(H, b"old")], &[]);
        assert_eq!(code(&r), "refused");
        assert!(r.unwrap_err().to_string().contains("older than the 1.1.0"));
        assert!(got.is_empty());
        assert_eq!(stored(d.path()), before);
        // the same release again is fine
        update(d.path(), "1.1.0", &[(H, b"h")], &[]).0.unwrap();
    }

    #[test]
    fn min_from_is_checked_against_the_stored_drivers_only() {
        let tar = kext_tar(A);
        let mut f = folder(&[(ACCEL, &tar)], &[(ACCEL, &tar)], &[]);
        let mut m: serde_json::Value = serde_json::from_slice(&f["manifest.json"]).unwrap();
        m["min_from"] = json!("1.1.0");
        let m = serde_json::to_vec(&m).unwrap();
        f.insert("manifest.json.sig".into(), sign_b64(&m).into_bytes());
        f.insert("manifest.json".into(), m);
        let run = |store: &Path| link_with(&Opener::new(image(&f, &[])), &offline, false, store, &|| ()).0;
        // nothing added before: no check
        run(tempfile::tempdir().unwrap().path()).unwrap();
        let d = tempfile::tempdir().unwrap();
        update(d.path(), "1.0.0", &[(H, b"h")], &[]).0.unwrap();
        let before = stored(d.path());
        let r = run(d.path());
        assert_eq!(code(&r), "refused");
        assert!(r.unwrap_err().to_string().contains("need 1.1.0 or newer"));
        assert_eq!(stored(d.path()), before);
        update(d.path(), "1.1.0", &[(H, b"h")], &[]).0.unwrap();
        run(d.path()).unwrap();
    }

    #[test]
    fn a_system_update_waiting_for_a_restart_is_refused() {
        let tar = kext_tar(A);
        let f = folder(&[(ACCEL, &tar)], &[(ACCEL, &tar)], &[]);
        refuses(image(&f, &[("anathema/update-pending", b"x")]), &offline, "pending", "restart");
        // one applied while the kernel was linking
        let mem = good();
        let before = snapshot(&mem);
        let store = tempfile::tempdir().unwrap();
        let pend = || {
            let fs = fatfs::FileSystem::new(mem.clone(), fatfs::FsOptions::new()).unwrap();
            fs.root_dir().create_file("anathema/update-pending").unwrap();
        };
        let (r, _) = link_with(&Opener::new(mem.clone()), &offline, false, store.path(), &pend);
        assert_eq!(code(&r), "pending", "{r:?}");
        let mut after = snapshot(&mem);
        after.remove("anathema/update-pending");
        assert_eq!(after, before);
        assert!(stored(store.path()).is_empty());
    }

    #[test]
    fn a_failed_write_puts_the_earlier_files_back() {
        use std::sync::atomic::Ordering::SeqCst;
        let count = {
            let o = Opener::new(good());
            run_on(&o, &offline, false).unwrap();
            o.writes.load(SeqCst)
        };
        let mut restored = 0;
        for n in 0..count {
            let mem = good();
            let before = snapshot(&mem);
            let mut o = Opener::new(mem.clone());
            o.fail_at = Some(n);
            let store = tempfile::tempdir().unwrap();
            let r = link_with(&o, &offline, false, store.path(), &|| ()).0;
            let after = snapshot(&mem);
            // the store follows the ESP, only once the new files are verified
            assert_eq!(stored(store.path()).is_empty(), r.is_err(), "write {n}");
            if code(&r) == "write" {
                restored += 1;
                for f in ["anathema/xkernel", "anathema/xkc.bin", "anathema/xargs.txt"] {
                    assert_eq!(after.get(f), before.get(f), "write {n}: {f}");
                }
            } else {
                // only the cleanup after the update is allowed to fail quietly
                assert!(r.is_ok(), "write {n}: {r:?}");
                assert_eq!(after["anathema/xkc.bin"], vec![22u8; 11000], "write {n}");
            }
        }
        assert!(restored > 0);
    }
}
