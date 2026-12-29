//! Everything the helper keeps on the normal (APFS) side: paths, status.json, install.json,
//! applied.json and the log.

use serde::Serialize;
use serde_json::{json, Value};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone)]
pub struct Paths {
    root: PathBuf,
}

impl Paths {
    /// `root` prefixes every absolute path (tests); use "/" for the real thing.
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Paths { root: root.into() }
    }
    fn abs(&self, p: &str) -> PathBuf {
        self.root.join(p.trim_start_matches('/'))
    }
    pub fn root(&self) -> &Path {
        &self.root
    }
    pub fn requests(&self) -> PathBuf {
        self.abs("/Library/Anathema/Updates/requests")
    }
    pub fn work(&self) -> PathBuf {
        self.abs("/Library/Anathema/Updates/work")
    }
    /// The logs handed to the app when it asks for them.
    pub fn logs(&self) -> PathBuf {
        self.abs("/Library/Anathema/Updates/logs")
    }
    pub fn status(&self) -> PathBuf {
        self.abs("/Library/Anathema/Updates/status.json")
    }
    pub fn applied(&self) -> PathBuf {
        self.abs("/Library/Anathema/Updates/applied.json")
    }
    /// Programs an update replaces: the new ones, the ones they replaced, and what was done so far. Root only.
    pub fn programs(&self) -> PathBuf {
        self.abs("/Library/Anathema/Updates/programs")
    }
    /// An update of the whole system: prepared files, the replaced ones, the journal, copies of keychains. Root only.
    pub fn whole_system(&self) -> PathBuf {
        self.abs("/Library/Anathema/Updates/system")
    }
    /// A path of the running system.
    pub fn system(&self, p: &str) -> PathBuf {
        self.abs(p)
    }
    pub fn install(&self) -> PathBuf {
        self.abs("/Library/Anathema/install.json")
    }
    pub fn app_pending(&self) -> PathBuf {
        self.abs("/Library/Anathema/Updates/app-pending.json")
    }
    /// The highest serial of a list of withdrawn updates accepted so far.
    pub fn revoked_serial(&self) -> PathBuf {
        self.abs("/Library/Anathema/revoked-serial")
    }
    /// The installed app's version. Info.plist in /Applications can be edited by admins, so it is not trusted.
    pub fn app_version(&self) -> PathBuf {
        self.abs("/Library/Anathema/app-version")
    }
    /// The version of the drivers last staged on the ESP, root only like app-version.
    pub fn drivers_version(&self) -> PathBuf {
        self.abs("/Library/Anathema/drivers-version")
    }
    /// The newest drivers ever staged, root only. Removing drivers keeps it, so an older set cannot come back.
    pub fn drivers_highwater(&self) -> PathBuf {
        self.abs("/Library/Anathema/drivers-highwater")
    }
    /// Which optional kinds of update an admin has turned on. Nothing writes it.
    pub fn features(&self) -> PathBuf {
        self.abs("/Library/Anathema/features.json")
    }
    /// What the last stage changed.
    pub fn drivers_applied(&self) -> PathBuf {
        self.abs("/Library/Anathema/Updates/drivers-applied.json")
    }
    /// The helper launchd runs: root owned, never inside the admin writable /Applications.
    pub fn helper(&self) -> PathBuf {
        self.abs("/Library/Anathema/anathema-update-helper")
    }
    /// The driver manager's program, the same way.
    pub fn driver_manager(&self) -> PathBuf {
        self.abs("/Library/Anathema/anathema-driver")
    }
    /// The notes of the graphics drivers that a card did not work (NVClean, src/kext/accelstate.h, and AnathemaHSW). Without them the next start tries again.
    pub fn graphics_records(&self) -> [PathBuf; 2] {
        ["nvclean", "anathema-hsw"].map(|d| self.abs(&format!("/private/var/db/{d}.accel")))
    }
    /// Which system starts, for the app to read (`start`).
    pub fn start(&self) -> PathBuf {
        self.abs("/Library/Anathema/Updates/start.json")
    }
    /// There while the start menu starts macOS first for an update's sake, though another system is first there (`menu`).
    pub fn other_first(&self) -> PathBuf {
        self.abs("/Library/Anathema/Updates/other-first")
    }
    /// There once the home of the account `uid` has been looked at (`home`).
    pub fn home_repaired(&self, uid: u32) -> PathBuf {
        self.abs(&format!("/Library/Anathema/home-repaired-{uid}"))
    }
    /// There once an old installer's log on the boot partition has been looked at (`oldlog`).
    pub fn install_log_cleared(&self) -> PathBuf {
        self.abs("/Library/Anathema/install-log-cleared")
    }

    /// what has been copied into this account's containers
    pub fn boxes(&self, uid: u32) -> PathBuf {
        self.abs(&format!("Library/Anathema/Updates/boxes-{uid}.json"))
    }
    pub fn users(&self) -> PathBuf {
        self.abs("/Users")
    }
    pub fn applications(&self) -> PathBuf {
        self.abs("/Applications")
    }
    pub fn log(&self) -> PathBuf {
        self.abs("/Library/Logs/Anathema/updater.log")
    }
}

/// RFC3339 UTC, whole seconds.
pub fn now_rfc3339() -> String {
    let secs = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0) as i64;
    rfc3339(secs)
}

pub fn rfc3339(secs: i64) -> String {
    let days = secs.div_euclid(86400);
    let rem = secs.rem_euclid(86400);
    // civil-from-days (Howard Hinnant)
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z.rem_euclid(146097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z", rem / 3600, rem % 3600 / 60, rem % 60)
}

/// Temp file in the same directory, then rename, so readers never see half a file.
pub fn write_atomic(path: &Path, data: &[u8], mode: u32) -> std::io::Result<()> {
    let dir = path.parent().unwrap_or(Path::new("."));
    fs::create_dir_all(dir)?;
    let tmp = dir.join(format!(".{}.tmp", path.file_name().and_then(|n| n.to_str()).unwrap_or("file")));
    let _ = fs::remove_file(&tmp);
    let mut opts = fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(mode);
    }
    #[cfg(not(unix))]
    let _ = mode;
    let mut f = opts.open(&tmp)?;
    f.write_all(data)?;
    f.sync_all()?;
    drop(f);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&tmp, fs::Permissions::from_mode(mode))?; // umask can only have removed bits
    }
    fs::rename(&tmp, path)?;
    // the name too: what comes next on the boot partition must not reach the drive before it
    let _ = fs::File::open(dir).and_then(|d| d.sync_all());
    Ok(())
}

pub fn log_line(paths: &Paths, msg: &str) {
    let p = paths.log();
    if let Some(d) = p.parent() {
        let _ = fs::create_dir_all(d);
    }
    if let Ok(mut f) = fs::OpenOptions::new().create(true).append(true).open(p) {
        // names from a staged folder end up here: one call is one line
        let line: String = msg.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
        let _ = writeln!(f, "{} {}", now_rfc3339(), line);
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Status {
    pub state: &'static str,
    pub action: &'static str,
    pub version: String,
    pub message: String,
    pub step: &'static str,
    pub progress: f64,
    pub at: String,
}

pub fn write_status(paths: &Paths, s: &Status) {
    if let Ok(data) = serde_json::to_vec_pretty(s) {
        if let Err(e) = write_atomic(&paths.status(), &data, 0o644) {
            log_line(paths, &format!("could not write status.json: {e}"));
        }
    }
}

pub fn read_install(paths: &Paths) -> Result<Value, String> {
    let data = fs::read(paths.install()).map_err(|_| "This Mac has no Anathema install record.".to_string())?;
    let v: Value = serde_json::from_slice(&data).map_err(|_| "The Anathema install record is damaged.".to_string())?;
    if !v.is_object() || v.get("system").and_then(Value::as_str).is_none() {
        return Err("The Anathema install record is damaged.".into());
    }
    Ok(v)
}

pub fn write_install(paths: &Paths, v: &Value) -> Result<(), String> {
    let data = serde_json::to_vec_pretty(v).map_err(|e| e.to_string())?;
    write_atomic(&paths.install(), &data, 0o644).map_err(|e| format!("could not write install.json: {e}"))
}

/// New install.json after applying: unknown keys survive.
pub fn install_after_apply(old: &Value, version: &str, comps: &[(String, String)]) -> Value {
    let mut new = old.clone();
    let prev = json!({"system": old["system"], "components": old.get("components").cloned().unwrap_or_else(|| json!({}))});
    let mut components = old.get("components").and_then(Value::as_object).cloned().unwrap_or_default();
    for (c, v) in comps {
        components.insert(c.clone(), json!(v));
    }
    let o = new.as_object_mut().unwrap();
    o.insert("previous".into(), prev);
    o.insert("system".into(), json!(version));
    o.insert("components".into(), Value::Object(components));
    o.insert("updated".into(), json!(now_rfc3339()));
    new
}

pub fn install_after_rollback(old: &Value) -> Result<Value, String> {
    let prev = old.get("previous").filter(|p| p.is_object()).ok_or("There is no earlier version to go back to.")?;
    let system = prev.get("system").and_then(Value::as_str).ok_or("The install record is damaged.")?;
    let mut new = old.clone();
    let o = new.as_object_mut().unwrap();
    o.insert("system".into(), json!(system));
    o.insert("components".into(), prev.get("components").cloned().unwrap_or_else(|| json!({})));
    o.insert("previous".into(), Value::Null);
    o.insert("updated".into(), json!(now_rfc3339()));
    Ok(new)
}
