//! The logic of the USB flasher, with no GTK in it (apps/shared/FLASHER.md): it starts the `anathema-flash` program,
//! reads its JSON-lines events, and keeps the state of the flow. The window draws `Flow`; auto mode (`run_auto`) and
//! the tests drive it without a window.
//!
//! Nothing here downloads, hashes, checks a signature, lists a disk or writes a byte. The helper does all of that.

use serde_json::Value;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const SEP: &str = "  /  ";
const CHANGED: &str = "That drive changed. Pick it again.";

// ---------------------------------------------------------------- what the helper says

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Disk {
    pub id: String,
    pub model: String,
    pub size: u64,
    pub bus: String,
    pub removable: bool,
    pub system: bool,
    /// may be written. Only these are ever shown.
    pub ok: bool,
    pub why: String,
    /// looks like another drive that is plugged in: shown with `why`, but it cannot be chosen
    pub alike: bool,
    pub serial: String,
    /// which drive it is, for the helper: passed back unread
    pub identity: String,
    /// what the person types to confirm: the name and the end of the serial number
    pub confirm: String,
    pub volumes: Vec<String>,
    pub partitions: usize,
}

impl Disk {
    pub fn from_value(v: &Value) -> Option<Disk> {
        let s = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_string();
        Some(Disk {
            id: v.get("id")?.as_str()?.to_string(),
            model: s("model"),
            size: v.get("size").and_then(Value::as_u64).unwrap_or(0),
            bus: s("bus"),
            removable: v.get("removable").and_then(Value::as_bool).unwrap_or(false),
            system: v.get("system").and_then(Value::as_bool).unwrap_or(true),
            // a drive that does not say it is fine is not fine
            ok: v.get("ok").and_then(Value::as_bool).unwrap_or(false),
            why: s("why"),
            alike: matches!(s("reason").as_str(), "not-alone" | "sector-size"),
            serial: s("serial"),
            identity: s("identity"),
            confirm: s("confirm"),
            volumes: v.get("volumes").and_then(Value::as_array).map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default(),
            partitions: v.get("partitions").and_then(Value::as_array).map_or(0, Vec::len),
        })
    }

    /// What the drive is called: the model, or the id when the model is empty.
    pub fn name(&self) -> String {
        if self.model.trim().is_empty() { self.id.clone() } else { self.model.trim().to_string() }
    }

    pub fn location(&self) -> String {
        format!("/dev/{}", self.id)
    }

    pub fn serial_text(&self) -> String {
        if self.serial.is_empty() { "no serial number".into() } else { format!("serial {}", self.serial) }
    }

    /// Is `now` still the drive that was picked? Gone, another drive with its name, or no longer allowed: no. When the text
    /// to type is another one, a drive was plugged in that looks like it.
    pub fn same_as(&self, now: &Disk) -> bool {
        now.id == self.id && now.model == self.model && now.size == self.size && now.identity == self.identity && now.confirm == self.confirm && now.ok && !now.system
    }

    fn volume_names(&self) -> Vec<String> {
        self.volumes.iter().map(|v| v.rsplit('/').next().filter(|s| !s.is_empty()).unwrap_or(v).to_string()).collect()
    }

    /// What is on the drive: the volume names, or how many partitions there are when none has a readable name.
    pub fn contents(&self) -> Option<String> {
        match (self.volumes.is_empty(), self.partitions) {
            (false, _) => Some(self.volume_names().join(", ")),
            (true, 0) => None,
            (true, 1) => Some("1 partition whose name we can\u{2019}t read. It may hold files.".into()),
            (true, n) => Some(format!("{n} partitions whose names we can\u{2019}t read. They may hold files.")),
        }
    }
}

/// "Erase and write" needs the text the helper asks for typed exactly (spaces around it do not count).
pub fn name_matches(typed: &str, disk: &Disk) -> bool {
    !typed.trim().is_empty() && typed.trim() == disk.confirm.trim()
}

/// Decimal sizes with one decimal at most: `31.9 GB`.
pub fn size_text(bytes: u64) -> String {
    let b = bytes as f64;
    let trim = |v: f64| {
        let s = format!("{v:.1}");
        s.strip_suffix(".0").map(String::from).unwrap_or(s)
    };
    if b >= 1e12 {
        format!("{} TB", trim(b / 1e12))
    } else if b >= 1e9 {
        format!("{} GB", trim(b / 1e9))
    } else if b >= 1e6 {
        format!("{} MB", trim(b / 1e6))
    } else {
        format!("{bytes} B")
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Ev {
    Step { id: String, title: String },
    Progress { done: u64, total: u64 },
    Log(String),
    Warn(String),
    Disk(Disk),
    Fetched { path: String, sha256: String, version: String },
    Next(Vec<String>),
    /// `macos-info`: whether a copy of macOS can be put on the drive, its download and the smallest drive for it.
    MacOs { available: bool, download: u64, drive: u64 },
    MacOsFetched(String),
    Error { code: String, text: String, hint: String, details: String },
    Done,
}

/// One line of the helper's output. Anything that is not a known event (not JSON, another event, a missing field) is `None`.
pub fn parse_line(line: &str) -> Option<Ev> {
    let v: Value = serde_json::from_str(line.trim()).ok()?;
    let s = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_string();
    Some(match v.get("event")?.as_str()? {
        "step" => Ev::Step { id: s("id"), title: s("title") },
        "progress" => Ev::Progress { done: v.get("done").and_then(Value::as_u64).unwrap_or(0), total: v.get("total").and_then(Value::as_u64).unwrap_or(0) },
        "log" => Ev::Log(s("text")),
        "warn" => Ev::Warn(s("text")),
        "disk" => Ev::Disk(Disk::from_value(&v)?),
        "fetched" => Ev::Fetched { path: v.get("path")?.as_str()?.to_string(), sha256: v.get("sha256")?.as_str()?.to_string(), version: s("version") },
        "macos" => Ev::MacOs { available: v.get("available")?.as_bool()?, download: v.get("download").and_then(Value::as_u64).unwrap_or(0), drive: v.get("drive").and_then(Value::as_u64).unwrap_or(0) },
        "macos-fetched" => Ev::MacOsFetched(v.get("path")?.as_str()?.to_string()),
        "next" => Ev::Next(v.get("steps").and_then(Value::as_array).map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default()),
        "error" => Ev::Error { code: s("code"), text: s("text"), hint: s("hint"), details: s("details") },
        "done" => Ev::Done,
        _ => return None,
    })
}

/// What the copy of macOS needs, in bytes: its download, and the smallest drive for it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MacOs {
    pub download: u64,
    pub drive: u64,
}

/// A download as "about X" wants it: whole gigabytes, or the plain size below one.
pub fn round_size(bytes: u64) -> String {
    if bytes < 1_000_000_000 { size_text(bytes) } else { format!("{:.0} GB", bytes as f64 / 1e9) }
}

/// The size on the box of the smallest drive that holds `bytes`. Drives hold a little less than they say (a "16 GB" one
/// about 15.5).
pub fn sold_size(bytes: u64) -> String {
    [4u64, 8, 16, 32, 64, 128, 256, 512].iter().find(|gb| bytes <= **gb * 968_750_000).map_or_else(|| size_text(bytes), |gb| format!("{gb} GB"))
}

// ---------------------------------------------------------------- finding and starting the helper

/// `anathema-flash` next to this program, else the path in `ANATHEMA_FLASH`.
pub fn find_helper() -> Result<PathBuf, String> {
    let name = if cfg!(windows) { "anathema-flash.exe" } else { "anathema-flash" };
    let beside = std::env::current_exe().ok().and_then(|e| e.parent().map(|d| d.join(name))).filter(|p| p.is_file());
    let from_env = std::env::var_os("ANATHEMA_FLASH").filter(|v| !v.is_empty()).map(PathBuf::from).filter(|p| p.is_file());
    beside.or(from_env).and_then(|p| p.canonicalize().ok()).ok_or_else(|| "anathema-flash was not found next to this program".to_string())
}

/// Where the helper keeps the downloaded image. Always passed on, because the elevated process has another home.
pub fn cache_dir() -> PathBuf {
    let base = std::env::var_os("XDG_CACHE_HOME").filter(|v| !v.is_empty()).map(PathBuf::from).or_else(|| std::env::var_os("HOME").filter(|v| !v.is_empty()).map(|h| PathBuf::from(h).join(".cache"))).unwrap_or_else(std::env::temp_dir);
    base.join("anathema").join("flash")
}

pub fn fetch_args(cache: &Path) -> Vec<String> {
    vec!["fetch".into(), "--json".into(), "--cache".into(), cache.display().to_string()]
}

/// The same download with the copy of macOS after it.
pub fn fetch_macos_args(cache: &Path) -> Vec<String> {
    let mut args = fetch_args(cache);
    args.push("--macos".into());
    args
}

pub fn macos_info_args() -> Vec<String> {
    vec!["macos-info".into(), "--json".into()]
}

pub fn disks_args() -> Vec<String> {
    vec!["disks".into(), "--json".into()]
}

pub struct Fetched {
    pub path: String,
    pub sha256: String,
}

/// `write --json --image F --sha256 H --disk ID --model M --size N --identity I --confirm TEXT`
pub fn write_args(f: &Fetched, d: &Disk) -> Vec<String> {
    vec![
        "write".into(),
        "--json".into(),
        "--image".into(),
        f.path.clone(),
        "--sha256".into(),
        f.sha256.clone(),
        "--disk".into(),
        d.id.clone(),
        "--model".into(),
        d.model.clone(),
        "--size".into(),
        d.size.to_string(),
        "--identity".into(),
        d.identity.clone(),
        "--confirm".into(),
        d.confirm.clone(),
    ]
}

#[derive(Debug, Clone, PartialEq)]
pub struct Launch {
    pub program: PathBuf,
    pub args: Vec<String>,
}

/// The program and arguments that run `args` with the helper: through `pkexec` (which keeps the pipe) when `elevate`.
pub fn launch(helper: &Path, args: Vec<String>, elevate: bool) -> Launch {
    if elevate {
        let mut all = vec![helper.display().to_string()];
        all.extend(args);
        Launch { program: "pkexec".into(), args: all }
    } else {
        Launch { program: helper.to_path_buf(), args }
    }
}

/// Is this process root already? (The effective user id is the second number of the `Uid:` line.)
fn is_root() -> bool {
    std::fs::read_to_string("/proc/self/status").ok().and_then(|s| s.lines().find(|l| l.starts_with("Uid:")).and_then(|l| l.split_whitespace().nth(2).map(|u| u == "0"))).unwrap_or(false)
}

/// Writing asks for the administrator, except as root and with the test drive (`ANATHEMA_FLASH_FAKE_DISK`, a file).
pub fn needs_elevation() -> bool {
    if std::env::var_os("ANATHEMA_FLASH_FAKE_DISK").is_some_and(|v| !v.is_empty()) {
        return false;
    }
    !is_root()
}

// ---------------------------------------------------------------- a running helper

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Fetch,
    Disks,
    Write,
    Info,
    Copy,
}

#[derive(Debug)]
pub struct Exit {
    pub code: Option<i32>,
    pub cancelled: bool,
    pub stderr: String,
    pub spawn_error: Option<String>,
}

#[derive(Debug)]
pub enum Body {
    Event(Ev),
    Exit(Exit),
}

#[derive(Debug)]
pub struct Msg {
    pub kind: Kind,
    pub job: u64,
    pub body: Body,
}

/// A started helper. `cancel` kills it.
#[derive(Clone)]
pub struct Handle {
    child: Option<Arc<Mutex<Child>>>,
    cancelled: Arc<AtomicBool>,
}

impl Handle {
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
        if let Some(c) = &self.child {
            let _ = c.lock().map(|mut c| c.kill());
        }
    }
}

type Tx = async_channel::Sender<Msg>;

/// Starts `l`. Events and the end come back on `tx`, tagged with `kind` and `job`.
pub fn spawn(l: &Launch, kind: Kind, job: u64, tx: Tx) -> Handle {
    let cancelled = Arc::new(AtomicBool::new(false));
    let end = move |tx: &Tx, code: Option<i32>, cancelled: bool, stderr: String, spawn_error: Option<String>| {
        let _ = tx.send_blocking(Msg { kind, job, body: Body::Exit(Exit { code, cancelled, stderr, spawn_error }) });
    };
    let mut child = match Command::new(&l.program).args(&l.args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn() {
        Ok(c) => c,
        Err(e) => {
            end(&tx, None, false, String::new(), Some(format!("could not start {}: {e}", l.program.display())));
            return Handle { child: None, cancelled };
        }
    };
    let stdout = child.stdout.take().expect("piped");
    let stderr = child.stderr.take().expect("piped");
    let child = Arc::new(Mutex::new(child));
    let handle = Handle { child: Some(child.clone()), cancelled: cancelled.clone() };
    std::thread::spawn(move || {
        // stderr is drained so the helper never blocks on a full pipe; only the end of it is kept
        let err = std::thread::spawn(move || {
            let mut bytes = Vec::new();
            let _ = BufReader::new(stderr).take(1 << 20).read_to_end(&mut bytes);
            let s = String::from_utf8_lossy(&bytes).into_owned();
            let mut keep = s.len().saturating_sub(4000);
            while !s.is_char_boundary(keep) {
                keep += 1;
            }
            s[keep..].to_string()
        });
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            if let Some(ev) = parse_line(&line) {
                let _ = tx.send_blocking(Msg { kind, job, body: Body::Event(ev) });
            }
        }
        // the lock is only held for a moment so `cancel` can always get in
        let code = loop {
            match child.lock().map(|mut c| c.try_wait()) {
                Ok(Ok(Some(s))) => break s.code(),
                Ok(Ok(None)) => std::thread::sleep(Duration::from_millis(20)),
                _ => break None,
            }
        };
        end(&tx, code, cancelled.load(Ordering::SeqCst), err.join().unwrap_or_default(), None);
    });
    handle
}

// ---------------------------------------------------------------- what to show while it runs

/// How long is left, from the last 30 seconds of progress. `None` until ten seconds of data.
#[derive(Default, Clone)]
pub struct Eta {
    start: Option<Instant>,
    samples: Vec<(f64, f64)>,
}

impl Eta {
    fn reset(&mut self) {
        self.start = None;
        self.samples.clear();
    }

    fn add(&mut self, fraction: f64) {
        let now = Instant::now();
        let t = now.duration_since(*self.start.get_or_insert(now)).as_secs_f64();
        self.samples.push((t, fraction));
        self.samples.retain(|(s, _)| t - s <= 30.0);
    }

    pub fn text(&self) -> Option<String> {
        self.text_at(self.start?.elapsed().as_secs_f64())
    }

    fn text_at(&self, t: f64) -> Option<String> {
        let (first, last) = (self.samples.first()?, self.samples.last()?);
        if t < 10.0 || last.0 - first.0 <= 1.0 || last.1 <= first.1 || last.1 >= 1.0 {
            return None;
        }
        let secs = (1.0 - last.1) / ((last.1 - first.1) / (last.0 - first.0));
        if !secs.is_finite() || secs <= 0.0 {
            return None;
        }
        let m = ((secs / 60.0).round() as u64).max(1);
        Some(if m == 1 { "about 1 minute left".into() } else { format!("about {m} minutes left") })
    }
}

/// The steps so far and the progress of the latest one.
#[derive(Default, Clone)]
pub struct Activity {
    /// (title, finished)
    pub steps: Vec<(String, bool)>,
    pub fraction: Option<f64>,
    pub done: u64,
    pub total: u64,
    pub logs: Vec<String>,
    /// the helper's id of the latest step
    pub step_id: String,
    eta: Eta,
}

impl Activity {
    pub fn title(&self) -> Option<&str> {
        self.steps.last().map(|s| s.0.as_str())
    }

    fn apply(&mut self, ev: &Ev) {
        match ev {
            Ev::Step { id, title } => {
                // the steps of the macOS copy have the app's own titles
                let title = match id.as_str() {
                    "macos" => "Downloading macOS",
                    "write-macos" => "Copying macOS to the drive",
                    "readback-macos" => "Checking the copy",
                    "table" => "Finishing the drive",
                    _ => title,
                };
                self.step_id = id.clone();
                if let Some(last) = self.steps.last_mut() {
                    last.1 = true;
                }
                self.steps.push((title.to_string(), false));
                self.eta.reset();
                (self.fraction, self.done, self.total) = (None, 0, 0);
            }
            Ev::Progress { done, total } if *total > 0 => {
                let f = (*done as f64 / *total as f64).min(1.0);
                self.eta.add(f);
                (self.fraction, self.done, self.total) = (Some(f), *done, *total);
            }
            Ev::Log(t) => self.logs.push(t.clone()),
            Ev::Warn(t) => self.logs.push(format!("warning: {t}")),
            _ => {}
        }
    }

    fn finish(&mut self) {
        if let Some(l) = self.steps.last_mut() {
            l.1 = true;
        }
        self.fraction = Some(1.0);
    }

    /// `{done} of {total}  /  {percent}%  /  about {n} minutes left`, with the parts that are unknown left out.
    pub fn progress_line(&self) -> Option<String> {
        let f = self.fraction?;
        let mut parts = Vec::new();
        if self.total > 0 {
            parts.push(format!("{} of {}", size_text(self.done), size_text(self.total)));
        }
        parts.push(format!("{:.0}%", f * 100.0));
        if f < 1.0 {
            parts.push(self.eta.text().unwrap_or_else(|| "Estimating the time\u{2026}".into()));
        }
        Some(parts.join(SEP))
    }
}

/// Why a step stopped, in words for the person. `details` is for the closed Details box.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Fail {
    pub code: String,
    pub text: String,
    pub hint: String,
    pub details: String,
}

const STOPPED_WHILE_WRITING: &str = "The drive is incomplete and will not start a PC. Your other drives were not touched. Unplug it, plug it back in and write it again. If it keeps happening, copy the details and ask in the Anathema Discord.";

fn build_fail(error: Option<Fail>, x: &Exit) -> Fail {
    let tail = x.stderr.trim();
    if let Some(mut f) = error {
        if !tail.is_empty() {
            f.details = format!("{}\n{tail}", f.details).trim().to_string();
        }
        return f;
    }
    let mut details = x.spawn_error.clone().unwrap_or_default();
    if let Some(c) = x.code {
        details = format!("exit code {c}");
    }
    if !tail.is_empty() {
        details = format!("{details}\n{tail}").trim().to_string();
    }
    Fail { code: "stopped".into(), text: "Anathema stopped before it finished.".into(), hint: "Nothing was written to any drive. Try again. If it keeps happening, copy the details and ask in the Anathema Discord.".into(), details }
}

// ---------------------------------------------------------------- the flow

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Stage {
    Welcome,
    Fetching,
    Choosing,
    Confirming,
    Writing,
    Done,
}

#[derive(Clone, PartialEq, Debug)]
pub enum Run {
    Idle,
    Running,
    Finished,
    Failed(Fail),
    /// the administrator prompt was declined or closed: nothing was written
    Declined,
}

struct Job {
    id: u64,
    handle: Handle,
}

pub struct Flow {
    pub stage: Stage,
    helper: Option<PathBuf>,
    cache: PathBuf,
    tx: Tx,
    next_job: u64,
    fetch: Option<Job>,
    disks: Option<Job>,
    write: Option<Job>,
    pub fetch_run: Run,
    pub write_run: Run,
    pub fetch_act: Activity,
    pub write_act: Activity,
    /// (path, sha256) of the verified image
    pub fetched: Option<(String, String)>,
    /// the drives that may be written, from the last finished listing
    pub drives: Vec<Disk>,
    /// plugged in, but they look like another drive: shown with the reason, never to be picked
    pub alike: Vec<Disk>,
    pub drives_loaded: bool,
    pub drives_error: Option<Fail>,
    pending: Vec<Disk>,
    pub picked: Option<String>,
    /// the drive as the person saw it when they went to Confirm
    pub confirming: Option<Disk>,
    /// set while the second listing before a write is running: what was typed
    recheck: Option<String>,
    last_typed: String,
    pub notice: Option<String>,
    pub next_steps: Vec<String>,
    fetch_err: Option<Fail>,
    write_err: Option<Fail>,
    write_done: bool,
    /// `None` until `macos-info` answers, and when the copy is not offered (also by a helper too old to know it)
    pub macos: Option<MacOs>,
    asked_macos: bool,
    pub wants_macos: bool,
    /// the downloaded copy, kept when the box is unticked
    pub macos_path: Option<String>,
    /// not `Idle` while the chosen drive waits for the copy, or after its download failed
    pub copy_run: Run,
    pub copy_act: Activity,
    /// the write stopped after the installer itself was written and checked
    pub copy_write_failed: bool,
    info: Option<Job>,
    copy: Option<Job>,
    copy_err: Option<Fail>,
    /// writing goes through pkexec
    elevate: bool,
}

impl Flow {
    pub fn new(helper: Option<PathBuf>, cache: PathBuf, tx: Tx) -> Flow {
        Flow {
            stage: Stage::Welcome,
            helper,
            cache,
            tx,
            next_job: 0,
            fetch: None,
            disks: None,
            write: None,
            fetch_run: Run::Idle,
            write_run: Run::Idle,
            fetch_act: Activity::default(),
            write_act: Activity::default(),
            fetched: None,
            drives: Vec::new(),
            alike: Vec::new(),
            drives_loaded: false,
            drives_error: None,
            pending: Vec::new(),
            picked: None,
            confirming: None,
            recheck: None,
            last_typed: String::new(),
            notice: None,
            next_steps: Vec::new(),
            fetch_err: None,
            write_err: None,
            write_done: false,
            macos: None,
            asked_macos: false,
            wants_macos: false,
            macos_path: None,
            copy_run: Run::Idle,
            copy_act: Activity::default(),
            copy_write_failed: false,
            info: None,
            copy: None,
            copy_err: None,
            elevate: needs_elevation(),
        }
    }

    pub fn helper_found(&self) -> bool {
        self.helper.is_some()
    }

    /// Something that must not be interrupted lightly runs: the download, or the write.
    pub fn busy(&self) -> bool {
        self.fetch_run == Run::Running || self.copy_run == Run::Running || (self.stage == Stage::Writing && self.write_run == Run::Running)
    }

    pub fn writing(&self) -> bool {
        self.stage == Stage::Writing && self.write_run == Run::Running
    }

    pub fn disks_running(&self) -> bool {
        self.disks.is_some()
    }

    pub fn picked_disk(&self) -> Option<&Disk> {
        self.picked.as_ref().and_then(|id| self.drives.iter().find(|d| &d.id == id))
    }

    pub fn image_size(&self) -> Option<u64> {
        self.fetched.as_ref().and_then(|f| std::fs::metadata(&f.0).ok()).map(|m| m.len())
    }

    fn start(&mut self, kind: Kind, args: Vec<String>, elevate: bool) {
        self.next_job += 1;
        let id = self.next_job;
        let handle = match &self.helper {
            Some(h) => spawn(&launch(h, args, elevate), kind, id, self.tx.clone()),
            None => {
                let _ = self.tx.send_blocking(Msg { kind, job: id, body: Body::Exit(Exit { code: None, cancelled: false, stderr: String::new(), spawn_error: Some("anathema-flash was not found next to this program".into()) }) });
                Handle { child: None, cancelled: Arc::new(AtomicBool::new(false)) }
            }
        };
        let job = Some(Job { id, handle });
        match kind {
            Kind::Fetch => self.fetch = job,
            Kind::Disks => self.disks = job,
            Kind::Write => self.write = job,
            Kind::Info => self.info = job,
            Kind::Copy => self.copy = job,
        }
    }

    /// Welcome: "Begin".
    pub fn begin(&mut self) {
        self.notice = None;
        self.start_fetch();
    }

    pub fn start_fetch(&mut self) {
        self.stage = Stage::Fetching;
        self.fetch_run = Run::Running;
        self.fetch_act = Activity::default();
        self.fetch_err = None;
        self.fetched = None;
        self.macos_path = None;
        let args = fetch_args(&self.cache);
        self.start(Kind::Fetch, args, false);
    }

    /// Kills the download (it carries on from where it was next time) and goes back to the start.
    pub fn cancel_fetch(&self) {
        if let Some(j) = &self.fetch {
            j.handle.cancel();
        }
    }

    /// Fetching, finished: "Choose a USB drive".
    pub fn go_choose(&mut self) {
        if self.fetch_run != Run::Finished {
            return;
        }
        self.stage = Stage::Choosing;
        self.confirming = None;
        self.write_run = Run::Idle;
        // no network; asked once
        if !self.asked_macos {
            self.asked_macos = true;
            self.start(Kind::Info, macos_info_args(), false);
        }
        self.start_disks();
    }

    pub fn set_wants_macos(&mut self, on: bool) {
        if self.stage != Stage::Choosing || self.copy_run != Run::Idle {
            return;
        }
        self.wants_macos = on && self.macos.is_some();
        if self.picked_disk().is_some_and(|d| self.too_small(d)) {
            self.picked = None;
        }
    }

    /// The copy is wanted and this drive cannot hold it.
    pub fn too_small(&self, d: &Disk) -> bool {
        self.wants_macos && self.macos.is_some_and(|m| d.size < m.drive)
    }

    /// Also "Try again": the helper carries on with the download by itself.
    pub fn start_copy(&mut self) {
        if self.stage != Stage::Choosing || self.copy_run == Run::Running || self.picked.is_none() {
            return;
        }
        self.notice = None;
        self.copy_run = Run::Running;
        self.copy_act = Activity::default();
        self.copy_err = None;
        let args = fetch_macos_args(&self.cache);
        self.start(Kind::Copy, args, false);
    }

    /// Stops the download (it resumes next time), or puts away its failure: back to the drives.
    pub fn cancel_copy(&mut self) {
        match (&self.copy_run, &self.copy) {
            (Run::Running, Some(j)) => j.handle.cancel(),
            _ => self.copy_run = Run::Idle,
        }
    }

    /// A fresh listing, unless one is already running. Called again every 2 seconds on the Choose screen.
    pub fn start_disks(&mut self) {
        if self.disks.is_none() {
            self.pending.clear();
            self.start(Kind::Disks, disks_args(), false);
        }
    }

    pub fn pick(&mut self, id: &str) {
        if self.copy_run == Run::Idle && self.drives.iter().any(|d| d.id == id && !self.too_small(d)) {
            self.picked = Some(id.to_string());
        }
    }

    pub fn go_confirm(&mut self) {
        if let Some(d) = self.picked_disk().cloned() {
            if self.too_small(&d) {
                return;
            }
            if self.wants_macos && self.macos_path.is_none() {
                self.start_copy();
                return;
            }
            self.confirming = Some(d);
            self.notice = None;
            self.stage = Stage::Confirming;
        }
    }

    pub fn back(&mut self) {
        match self.stage {
            Stage::Confirming => {
                self.confirming = None;
                self.go_choose();
            }
            Stage::Choosing => self.stage = Stage::Fetching,
            _ => {}
        }
    }

    /// "Erase and write". The drive is listed once more first: if it is gone or changed, nothing is started and the
    /// person is sent back to pick again (`write` checks it all again itself; this is for the message).
    pub fn confirm_write(&mut self, typed: &str) -> Result<(), &'static str> {
        let d = self.confirming.clone().ok_or("No USB drive is chosen.")?;
        if !name_matches(typed, &d) {
            return Err("What was typed does not match the drive.");
        }
        if self.fetched.is_none() {
            return Err("The installer is not ready yet.");
        }
        self.last_typed = typed.trim().to_string();
        self.stage = Stage::Writing;
        self.write_run = Run::Running;
        self.write_act = Activity::default();
        self.write_err = None;
        self.write_done = false;
        self.copy_write_failed = false;
        self.recheck = Some(self.last_typed.clone());
        // a listing that started before this one could be out of date: its answer is not used
        self.disks = None;
        self.start_disks();
        Ok(())
    }

    /// "Try again" after the prompt was declined.
    pub fn retry_write(&mut self) {
        let typed = self.last_typed.clone();
        let _ = self.confirm_write(&typed);
    }

    /// After a failed write: back to Confirm, which starts blank.
    pub fn confirm_again(&mut self) {
        // the downloaded copy was refused: choosing the drive again fetches it again
        if self.wants_macos && self.macos_path.is_none() {
            return self.choose_another();
        }
        self.write_run = Run::Idle;
        self.stage = Stage::Confirming;
    }

    /// "Choose another USB drive".
    pub fn choose_another(&mut self) {
        self.picked = None;
        self.confirming = None;
        self.write_run = Run::Idle;
        self.stage = Stage::Choosing;
        self.start_disks();
    }

    pub fn on_msg(&mut self, m: Msg) {
        let current = match m.kind {
            Kind::Fetch => &self.fetch,
            Kind::Disks => &self.disks,
            Kind::Write => &self.write,
            Kind::Info => &self.info,
            Kind::Copy => &self.copy,
        };
        if current.as_ref().map(|j| j.id) != Some(m.job) {
            return;
        }
        match (m.kind, m.body) {
            (Kind::Fetch, Body::Event(e)) => self.fetch_event(e),
            (Kind::Fetch, Body::Exit(x)) => self.fetch_exit(x),
            (Kind::Disks, Body::Event(e)) => self.disks_event(e),
            (Kind::Disks, Body::Exit(x)) => self.disks_exit(x),
            (Kind::Write, Body::Event(e)) => self.write_event(e),
            (Kind::Write, Body::Exit(x)) => self.write_exit(x),
            // an older helper fails here without an event: not offered
            (Kind::Info, Body::Event(Ev::MacOs { available, download, drive })) => self.macos = available.then_some(MacOs { download, drive }),
            (Kind::Info, Body::Event(_)) => {}
            (Kind::Info, Body::Exit(x)) => {
                self.info = None;
                if x.code != Some(0) {
                    self.macos = None;
                }
            }
            (Kind::Copy, Body::Event(e)) => self.copy_event(e),
            (Kind::Copy, Body::Exit(x)) => self.copy_exit(x),
        }
    }

    fn copy_event(&mut self, e: Ev) {
        match &e {
            Ev::Fetched { path, sha256, .. } => self.fetched = Some((path.clone(), sha256.clone())),
            Ev::MacOsFetched(path) => self.macos_path = Some(path.clone()),
            Ev::Error { code, text, hint, details } => self.copy_err = Some(Fail { code: code.clone(), text: text.clone(), hint: hint.clone(), details: details.clone() }),
            _ => self.copy_act.apply(&e),
        }
    }

    fn copy_exit(&mut self, x: Exit) {
        self.copy = None;
        if x.cancelled {
            self.copy_run = Run::Idle;
        } else if x.code == Some(0) && self.macos_path.is_some() {
            self.copy_act.finish();
            self.copy_run = Run::Idle;
            self.go_confirm();
        } else {
            self.copy_run = Run::Failed(build_fail(self.copy_err.take(), &x));
        }
    }

    fn fetch_event(&mut self, e: Ev) {
        match &e {
            Ev::Fetched { path, sha256, .. } => self.fetched = Some((path.clone(), sha256.clone())),
            Ev::Error { code, text, hint, details } => self.fetch_err = Some(Fail { code: code.clone(), text: text.clone(), hint: hint.clone(), details: details.clone() }),
            _ => self.fetch_act.apply(&e),
        }
    }

    fn fetch_exit(&mut self, x: Exit) {
        self.fetch = None;
        if x.cancelled {
            self.stage = Stage::Welcome;
            self.fetch_run = Run::Idle;
            self.notice = Some("Stopped. What was downloaded is kept, so it carries on from there next time.".into());
        } else if x.code == Some(0) && self.fetched.is_some() {
            self.fetch_act.finish();
            self.fetch_run = Run::Finished;
        } else {
            self.fetch_run = Run::Failed(build_fail(self.fetch_err.take(), &x));
        }
    }

    fn disks_event(&mut self, e: Ev) {
        match e {
            Ev::Disk(d) => self.pending.push(d),
            Ev::Error { code, text, hint, details } => self.drives_error = Some(Fail { code, text, hint, details }),
            _ => {}
        }
    }

    fn disks_exit(&mut self, x: Exit) {
        self.disks = None;
        let recheck = self.recheck.take();
        if x.code != Some(0) {
            let f = build_fail(self.drives_error.take(), &x);
            if recheck.is_some() {
                self.write_run = Run::Failed(f);
            } else {
                self.drives_error = Some(f);
            }
            return;
        }
        self.drives_error = None;
        self.drives_loaded = true;
        let (mut list, rest): (Vec<Disk>, Vec<Disk>) = self.pending.drain(..).partition(|d| d.ok && !d.system);
        self.alike = rest.into_iter().filter(|d| d.alike && !d.system).collect();
        list.sort_by(|a, b| a.id.cmp(&b.id));
        let chosen = self.picked_disk().map(|d| d.identity.clone());
        self.drives = list;
        if recheck.is_some() {
            self.recheck_done();
        } else if self.stage == Stage::Choosing && self.picked_disk().map(|d| d.identity.clone()) != chosen {
            // the chosen drive was taken out, or another one has its name now
            self.picked = None;
        }
    }

    fn recheck_done(&mut self) {
        let Some(seen) = self.confirming.clone() else { return };
        match self.drives.iter().find(|d| d.id == seen.id).filter(|now| seen.same_as(now)).cloned() {
            Some(now) => {
                let Some(f) = self.fetched.clone() else { return };
                let mut args = write_args(&Fetched { path: f.0, sha256: f.1 }, &now);
                if let Some(pack) = self.macos_path.clone().filter(|_| self.wants_macos) {
                    args.extend(["--macos".into(), pack]);
                }
                let elevate = self.elevate;
                self.start(Kind::Write, args, elevate);
            }
            None => {
                self.notice = Some(CHANGED.into());
                self.picked = None;
                self.confirming = None;
                self.write_run = Run::Idle;
                self.stage = Stage::Choosing;
                self.start_disks();
            }
        }
    }

    fn write_event(&mut self, e: Ev) {
        match &e {
            Ev::Next(steps) => self.next_steps = steps.clone(),
            Ev::Done => self.write_done = true,
            Ev::Error { code, text, hint, details } => self.write_err = Some(Fail { code: code.clone(), text: text.clone(), hint: hint.clone(), details: details.clone() }),
            _ => self.write_act.apply(&e),
        }
    }

    fn write_exit(&mut self, x: Exit) {
        self.write = None;
        if x.code == Some(0) && self.write_done {
            self.write_act.finish();
            self.write_run = Run::Finished;
            self.stage = Stage::Done;
        } else if x.code == Some(126) && self.write_err.is_none() {
            // pkexec: 126 is a closed prompt
            self.write_run = Run::Declined;
        } else if x.code == Some(127) && self.write_err.is_none() && !x.stderr.trim().is_empty() {
            // and 127 "not authorized", or a desktop where nothing can ask for the password
            self.write_run = Run::Failed(Fail { code: "admin".into(), text: "Administrator access didn\u{2019}t work.".into(), hint: "Nothing was written. Try again. If no password window appears, open a terminal in the app\u{2019}s folder and run: sudo ./anathema-flash".into(), details: x.stderr.trim().to_string() });
        } else {
            // `macos`: the installer is good and only the copy is missing. `macos-table` and every other code are not that.
            let code = self.write_err.as_ref().map(|f| f.code.as_str());
            self.copy_write_failed = code == Some("macos");
            if code == Some("macos-pack") {
                self.macos_path = None;
            }
            let said = self.write_err.is_some();
            let mut fail = build_fail(self.write_err.take(), &x);
            // it ended without saying why: the drive was cleared when the write step was announced
            let wrote = self.write_act.steps.len() > 3;
            if !said && wrote {
                fail.hint = STOPPED_WHILE_WRITING.into();
            }
            // what the helper logged, such as where the read back differed, goes with the details a person sends
            if !self.write_act.logs.is_empty() {
                fail.details = format!("{}\n{}", self.write_act.logs.join("\n"), fail.details).trim().to_string();
            }
            self.write_run = Run::Failed(fail);
        }
    }
}

// ---------------------------------------------------------------- auto mode

/// The whole flow with no clicks: the first drive that may be written, its name typed, written. Prints the next steps
/// on `out` and returns 0 at Done; any failure prints its text and hint on stderr and returns 1. No window is needed.
pub fn run_auto(helper: Option<PathBuf>, cache: PathBuf, out: &mut dyn Write) -> i32 {
    let (tx, rx) = async_channel::unbounded();
    let mut f = Flow::new(helper, cache, tx);
    f.begin();
    loop {
        let fail = |f: &Fail| {
            eprintln!("{}\n{}", f.text, f.hint);
            if !f.details.is_empty() {
                eprintln!("{}", f.details);
            }
            1
        };
        match f.stage {
            Stage::Done => {
                for (i, s) in f.next_steps.iter().enumerate() {
                    let _ = writeln!(out, "{}. {s}", i + 1);
                }
                return 0;
            }
            Stage::Fetching => match f.fetch_run.clone() {
                Run::Finished => f.go_choose(),
                Run::Failed(e) => return fail(&e),
                _ => {}
            },
            Stage::Choosing => {
                if let Some(n) = &f.notice {
                    eprintln!("{n}");
                    return 1;
                }
                if let Some(e) = f.drives_error.clone() {
                    return fail(&e);
                }
                if f.drives_loaded && !f.disks_running() {
                    let Some(d) = f.drives.first().cloned() else {
                        eprintln!("No USB drive found. Plug one in (2 GB or bigger). If it is plugged in, try another port. It does not need to be formatted.");
                        return 1;
                    };
                    f.pick(&d.id);
                    f.go_confirm();
                    if let Err(e) = f.confirm_write(&d.confirm) {
                        eprintln!("{e}");
                        return 1;
                    }
                }
            }
            Stage::Writing => match f.write_run.clone() {
                Run::Failed(e) => return fail(&e),
                Run::Declined => {
                    eprintln!("Administrator access is needed to write the drive. Nothing was written.");
                    return 1;
                }
                _ => {}
            },
            Stage::Welcome => {
                // a cancelled download cannot happen here, but a missing helper ends up as a failure above
                eprintln!("{}", f.notice.clone().unwrap_or_else(|| "Stopped.".into()));
                return 1;
            }
            Stage::Confirming => return 1,
        }
        match rx.recv_blocking() {
            Ok(m) => f.on_msg(m),
            Err(_) => return 1,
        }
    }
}

// ---------------------------------------------------------------- tests

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn disk(id: &str, model: &str, size: u64, ok: bool) -> Disk {
        Disk { id: id.into(), model: model.into(), size, ok, removable: true, serial: "SN0C41".into(), identity: "aa".into(), confirm: format!("{} 0C41", model.trim()), ..Default::default() }
    }

    #[test]
    fn events_parse_and_junk_is_ignored() {
        assert_eq!(parse_line(r#"{"event":"step","id":"write","title":"Writing"}"#), Some(Ev::Step { id: "write".into(), title: "Writing".into() }));
        assert_eq!(parse_line(r#"{"event":"progress","done":5,"total":10,"unit":"bytes","extra":1}"#), Some(Ev::Progress { done: 5, total: 10 }));
        assert_eq!(parse_line(r#"{"event":"fetched","path":"/a/b.img","sha256":"ab","version":"0.0.1"}"#), Some(Ev::Fetched { path: "/a/b.img".into(), sha256: "ab".into(), version: "0.0.1".into() }));
        assert_eq!(parse_line(r#"{"event":"next","steps":["one","two"]}"#), Some(Ev::Next(vec!["one".into(), "two".into()])));
        assert_eq!(parse_line(r#"{"event":"error","code":"x","text":"t","hint":"h"}"#), Some(Ev::Error { code: "x".into(), text: "t".into(), hint: "h".into(), details: String::new() }));
        assert_eq!(parse_line(r#"{"event":"done"}"#), Some(Ev::Done));
        assert_eq!(parse_line(r#"{"event":"somethingnew"}"#), None);
        assert_eq!(parse_line("not json at all"), None);
        assert_eq!(parse_line(""), None);
        assert_eq!(parse_line(r#"{"event":"disk"}"#), None);
    }

    #[test]
    fn a_disk_event_carries_every_field() {
        let v = json!({"event":"disk","id":"sdb","model":"SanDisk Ultra","size":32_000_000_000u64,"bus":"usb","removable":true,"system":false,"ok":true,"why":"","reason":"","serial":"SN0C41","identity":"aa","confirm":"SanDisk Ultra 0C41","volumes":["/media/x/STICK"],"partitions":[{"id":"sdb1","size":1}]});
        let Some(Ev::Disk(d)) = parse_line(&v.to_string()) else { panic!("not a disk") };
        assert_eq!((d.id.as_str(), d.model.as_str(), d.size, d.ok, d.system, d.partitions), ("sdb", "SanDisk Ultra", 32_000_000_000, true, false, 1));
        assert_eq!(d.contents().as_deref(), Some("STICK"));
        assert_eq!((d.serial.as_str(), d.identity.as_str(), d.confirm.as_str()), ("SN0C41", "aa", "SanDisk Ultra 0C41"));
        // a drive that does not say `ok` is not offered
        let v = json!({"id":"sdc","model":"m","size":1,"system":false});
        assert!(!Disk::from_value(&v).unwrap().ok);
    }

    #[test]
    fn names_match_exactly_but_spaces_around_do_not_count() {
        let d = disk("sdb", "SanDisk Ultra", 1, true);
        assert!(name_matches("SanDisk Ultra 0C41", &d));
        assert!(name_matches("  SanDisk Ultra 0C41 ", &d));
        assert!(!name_matches("sandisk ultra 0c41", &d));
        assert!(!name_matches("SanDisk Ultra", &d), "the name alone");
        assert!(!name_matches("0C41", &d));
        assert!(!name_matches("", &d));
        // no model: the id is the name
        let d = disk("sdc", "  ", 1, true);
        assert_eq!(d.name(), "sdc");
        // a helper that does not say what to type: nothing confirms
        let d = Disk { confirm: String::new(), ..d };
        assert!(!name_matches("", &d) && !name_matches("sdc", &d));
    }

    #[test]
    fn write_argv_is_what_the_helper_wants() {
        let f = Fetched { path: "/c/img.zst".into(), sha256: "abc".into() };
        let d = disk("sdb", " SanDisk Ultra ", 32_000_000_000, true);
        let a = write_args(&f, &d);
        assert_eq!(a, ["write", "--json", "--image", "/c/img.zst", "--sha256", "abc", "--disk", "sdb", "--model", " SanDisk Ultra ", "--size", "32000000000", "--identity", "aa", "--confirm", "SanDisk Ultra 0C41"]);
        // elevated through pkexec, which keeps the pipe; the helper's path is passed whole
        let l = launch(Path::new("/opt/a/anathema-flash"), a.clone(), true);
        assert_eq!(l.program, PathBuf::from("pkexec"));
        assert_eq!(l.args[0], "/opt/a/anathema-flash");
        assert_eq!(&l.args[1..], &a[..]);
        let l = launch(Path::new("/opt/a/anathema-flash"), a.clone(), false);
        assert_eq!((l.program, l.args), (PathBuf::from("/opt/a/anathema-flash"), a));
        assert_eq!(fetch_args(Path::new("/c")), ["fetch", "--json", "--cache", "/c"]);
        assert_eq!(disks_args(), ["disks", "--json"]);
    }

    #[test]
    fn same_drive_means_the_same_one_and_still_allowed() {
        let a = disk("sdb", "X", 100, true);
        assert!(a.same_as(&disk("sdb", "X", 100, true)));
        assert!(!a.same_as(&disk("sdb", "Y", 100, true)));
        assert!(!a.same_as(&disk("sdb", "X", 200, true)));
        assert!(!a.same_as(&disk("sdc", "X", 100, true)));
        assert!(!a.same_as(&disk("sdb", "X", 100, false)));
        assert!(!a.same_as(&Disk { system: true, ..disk("sdb", "X", 100, true) }));
        // another stick of the same make, and one plugged in that ends in the same characters
        assert!(!a.same_as(&Disk { identity: "bb".into(), ..disk("sdb", "X", 100, true) }));
        assert!(!a.same_as(&Disk { confirm: "X N0C41".into(), ..disk("sdb", "X", 100, true) }));
    }

    #[test]
    fn sizes_are_decimal_with_one_decimal() {
        assert_eq!(size_text(31_900_000_000), "31.9 GB");
        assert_eq!(size_text(32_000_000_000), "32 GB");
        assert_eq!(size_text(1_500_000_000), "1.5 GB");
        assert_eq!(size_text(8 << 20), "8.4 MB");
    }

    /// A stand-in helper: `disks` prints the lines of `disks.out` next to it, anything else exits at once.
    fn fake_helper(dir: &Path) -> PathBuf {
        let p = dir.join("flash.sh");
        std::fs::write(&p, "#!/bin/sh\nif [ \"$1\" = disks ]; then cat \"$(dirname \"$0\")/disks.out\"; exit 0; fi\nexit 3\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        // another test thread can fork while the script is still open for writing, and then exec fails with
        // "text file busy": run it once here until it starts, so the real spawn later cannot hit that
        for _ in 0..200 {
            match Command::new(&p).arg("probe").stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status() {
                Err(e) if e.raw_os_error() == Some(26) => std::thread::sleep(Duration::from_millis(10)),
                _ => break,
            }
        }
        p
    }

    fn scratch(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("anathema-installer-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn disk_line(id: &str, model: &str, size: u64, ok: bool) -> String {
        json!({"event":"disk","id":id,"model":model,"size":size,"bus":"usb","removable":ok,"system":!ok,"ok":ok,"why":if ok {""} else {"Not a USB drive."},"serial":"SN0C41","identity":"aa","confirm":format!("{model} 0C41"),"volumes":[],"partitions":[]}).to_string()
    }

    /// Reads messages until `until` holds.
    fn pump(f: &mut Flow, rx: &async_channel::Receiver<Msg>, until: impl Fn(&Flow) -> bool) {
        let end = Instant::now() + Duration::from_secs(120);
        while !until(f) {
            match rx.try_recv() {
                Ok(m) => f.on_msg(m),
                Err(_) if Instant::now() > end => panic!("the helper never answered (stage {:?}, fetch {:?}, write {:?})", f.stage, f.fetch_run, f.write_run),
                Err(_) => std::thread::sleep(Duration::from_millis(5)),
            }
        }
    }

    #[test]
    fn a_drive_that_may_not_be_written_is_never_offered() {
        let dir = scratch("offer");
        std::fs::write(dir.join("disks.out"), [disk_line("sda", "Internal SSD", 500_000_000_000, false), disk_line("sdb", "Good Drive", 16_000_000_000, true), disk_line("sdc", "Tiny", 1_000_000, false)].join("\n") + "\n").unwrap();
        let (tx, rx) = async_channel::unbounded();
        let mut f = Flow::new(Some(fake_helper(&dir)), dir.join("cache"), tx);
        f.stage = Stage::Choosing;
        f.start_disks();
        pump(&mut f, &rx, |f| f.drives_loaded);
        assert_eq!(f.drives.iter().map(|d| d.id.as_str()).collect::<Vec<_>>(), ["sdb"]);
        // picking an id that was never offered does nothing
        f.pick("sda");
        assert!(f.picked.is_none());
        f.pick("sdb");
        assert_eq!(f.picked.as_deref(), Some("sdb"));
        assert!(f.alike.is_empty());
        // two that cannot be told apart: kept to be shown, but never to be picked
        let twin = |id: &str| json!({"event":"disk","id":id,"model":"Twin","size":16_000_000_000u64,"system":false,"ok":false,"reason":"not-alone","why":"Leave only this one plugged in."}).to_string() + "\n";
        std::fs::write(dir.join("disks.out"), twin("sdd") + &twin("sde")).unwrap();
        f.start_disks();
        pump(&mut f, &rx, |f| !f.disks_running());
        assert!(f.drives.is_empty() && f.picked.is_none());
        assert_eq!(f.alike.iter().map(|d| (d.id.as_str(), d.why.as_str())).collect::<Vec<_>>(), [("sdd", "Leave only this one plugged in."), ("sde", "Leave only this one plugged in.")]);
        f.pick("sdd");
        assert!(f.picked.is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_changed_drive_is_refused_before_anything_is_written() {
        let dir = scratch("changed");
        let out = dir.join("disks.out");
        std::fs::write(&out, disk_line("sdb", "Good Drive", 16_000_000_000, true) + "\n").unwrap();
        let (tx, rx) = async_channel::unbounded();
        let mut f = Flow::new(Some(fake_helper(&dir)), dir.join("cache"), tx);
        f.fetched = Some(("/nowhere/img".into(), "00".into()));
        f.fetch_run = Run::Finished;
        f.stage = Stage::Fetching;
        f.go_choose();
        pump(&mut f, &rx, |f| f.drives_loaded);
        f.pick("sdb");
        f.go_confirm();
        assert_eq!(f.stage, Stage::Confirming);
        assert!(f.confirm_write("wrong name").is_err());
        assert_eq!(f.stage, Stage::Confirming);
        // another drive of the same name but a different size is there when the person presses the button
        std::fs::write(&out, disk_line("sdb", "Good Drive", 32_000_000_000, true) + "\n").unwrap();
        f.confirm_write("Good Drive 0C41").unwrap();
        pump(&mut f, &rx, |f| f.stage != Stage::Writing);
        assert_eq!(f.stage, Stage::Choosing);
        assert_eq!(f.notice.as_deref(), Some("That drive changed. Pick it again."));
        assert!(f.picked.is_none() && f.write.is_none());
        assert_eq!(f.write_run, Run::Idle);
        // and a drive that is gone
        pump(&mut f, &rx, |f| !f.disks_running());
        f.pick("sdb");
        f.go_confirm();
        std::fs::write(&out, "").unwrap();
        f.confirm_write("Good Drive 0C41").unwrap();
        pump(&mut f, &rx, |f| f.stage != Stage::Writing);
        assert_eq!(f.stage, Stage::Choosing);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The real debug `anathema-flash` with its test hooks: fetch, list the drive, write, and the file holds the image.
    #[test]
    fn the_real_helper_fetches_lists_and_writes_a_test_drive() {
        let here = Path::new(env!("CARGO_MANIFEST_DIR"));
        let helper = std::env::var_os("ANATHEMA_FLASH").map(PathBuf::from).filter(|p| p.is_file()).or_else(|| Some(here.join("../../target/debug/anathema-flash")).filter(|p| p.is_file()));
        let Some(helper) = helper else {
            eprintln!("SKIPPED: anathema-flash not found. Run `cargo build -p anathema-flash` in the repo root, or set ANATHEMA_FLASH.");
            return;
        };
        let dir = scratch("real");
        let rel = dir.join("rel");
        let made = Command::new(&helper).args(["test-release", "--out"]).arg(&rel).args(["--version", "0.0.1", "--mb", "8"]).output().unwrap();
        if !made.status.success() {
            eprintln!("SKIPPED: this anathema-flash has no test hooks (it is a release build)");
            return;
        }
        let info: Value = serde_json::from_slice(&made.stdout).expect("test-release prints JSON");
        let drive = dir.join("drive.img");
        // the only test in this program that sets variables, and the helper children read them
        std::env::set_var("ANATHEMA_FLASH_TEST_KEY", info["test_key"].as_str().unwrap());
        std::env::set_var("ANATHEMA_FLASH_FAKE_DISK", &drive);
        std::env::set_var("ANATHEMA_FLASH_BASE", &rel);
        std::env::set_var("ANATHEMA_FLASH_VERSION", "0.0.1");

        // by hand, step by step
        let (tx, rx) = async_channel::unbounded();
        let mut f = Flow::new(Some(helper.clone()), dir.join("cache"), tx);
        f.begin();
        assert_eq!(f.stage, Stage::Fetching);
        pump(&mut f, &rx, |f| f.fetch_run != Run::Running);
        assert_eq!(f.fetch_run, Run::Finished, "fetch failed");
        assert!(f.fetch_act.steps.len() >= 2, "no step events came through");
        f.go_choose();
        pump(&mut f, &rx, |f| f.drives_loaded);
        assert_eq!(f.drives.len(), 1);
        assert_eq!(f.drives[0].name(), "Test drive (file)");
        f.pick("testfile");
        f.go_confirm();
        f.confirm_write("Test drive (file) FILE").unwrap();
        pump(&mut f, &rx, |f| f.stage == Stage::Done || matches!(f.write_run, Run::Failed(_) | Run::Declined));
        assert_eq!(f.stage, Stage::Done, "write ended with {:?}", f.write_run);
        assert!(!f.next_steps.is_empty());
        let sha = |p: &Path| {
            use sha2::{Digest, Sha256};
            let b = std::fs::read(p).unwrap();
            Sha256::digest(&b).iter().map(|x| format!("{x:02x}")).collect::<String>()
        };
        // the drive file is the image, byte for byte (the file is as long as the image: no padding)
        assert_eq!(std::fs::metadata(&drive).unwrap().len(), info["raw_bytes"].as_u64().unwrap());
        assert_eq!(sha(&drive), info["raw_sha256"].as_str().unwrap());

        // and the same by auto mode, over a fresh drive file
        std::fs::remove_file(&drive).unwrap();
        let mut out = Vec::new();
        assert_eq!(run_auto(Some(helper), dir.join("cache2"), &mut out), 0);
        assert!(String::from_utf8(out).unwrap().starts_with("1. "));
        assert_eq!(sha(&drive), info["raw_sha256"].as_str().unwrap());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_missing_helper_is_a_failure_not_a_hang() {
        let (tx, rx) = async_channel::unbounded();
        let mut f = Flow::new(None, PathBuf::from("/nonexistent"), tx);
        f.begin();
        pump(&mut f, &rx, |f| f.fetch_run != Run::Running);
        assert!(matches!(f.fetch_run, Run::Failed(_)));
        assert_eq!(run_auto(None, PathBuf::from("/nonexistent"), &mut Vec::new()), 1);
    }

    #[test]
    fn a_failure_shows_the_helper_words_or_a_plain_fallback() {
        let x = Exit { code: Some(2), cancelled: false, stderr: "boom\n".into(), spawn_error: None };
        let f = build_fail(Some(Fail { code: "fetch".into(), text: "No network.".into(), hint: "Check it.".into(), details: String::new() }), &x);
        assert_eq!((f.text.as_str(), f.hint.as_str(), f.details.as_str()), ("No network.", "Check it.", "boom"));
        let f = build_fail(None, &x);
        assert!(!f.text.contains("exit") && f.details.contains("exit code 2") && f.details.contains("boom"));
    }

    #[test]
    fn declined_prompt_is_not_a_failure() {
        let (tx, _rx) = async_channel::unbounded();
        let mut f = Flow::new(None, PathBuf::new(), tx);
        f.write = Some(Job { id: 9, handle: Handle { child: None, cancelled: Arc::new(AtomicBool::new(false)) } });
        f.on_msg(Msg { kind: Kind::Write, job: 9, body: Body::Exit(Exit { code: Some(126), cancelled: false, stderr: "Error executing command as another user: Request dismissed".into(), spawn_error: None }) });
        assert_eq!(f.write_run, Run::Declined);
    }

    #[test]
    fn a_desktop_that_cannot_ask_for_the_password_is_told_apart_from_a_declined_prompt() {
        let (tx, _rx) = async_channel::unbounded();
        let mut f = Flow::new(None, PathBuf::new(), tx);
        f.write = Some(Job { id: 9, handle: Handle { child: None, cancelled: Arc::new(AtomicBool::new(false)) } });
        f.on_msg(Msg { kind: Kind::Write, job: 9, body: Body::Exit(Exit { code: Some(127), cancelled: false, stderr: "Error executing command as another user: No authentication agent found.\n".into(), spawn_error: None }) });
        let Run::Failed(e) = &f.write_run else { panic!("{:?}", f.write_run) };
        assert_eq!(e.code, "admin");
        assert!(e.hint.contains("Nothing was written") && e.hint.contains("sudo ./anathema-flash"));
        assert_eq!(e.details, "Error executing command as another user: No authentication agent found.");
    }

    /// A helper that knows the macOS copy: each command prints a file next to it and exits with the matching code.
    /// Every command line is kept in `calls`. With a file `hang` the copy's download never ends.
    const COPY_HELPER: &str = r#"#!/bin/sh
d=$(dirname "$0")
[ "$1" = probe ] && exit 0
echo "$*" >> "$d/calls"
say() { cat "$d/$1.out" 2>/dev/null; exit "$(cat "$d/$1.code" 2>/dev/null || echo 0)"; }
case "$*" in
  macos-info*) say info ;;
  disks*) say disks ;;
  fetch*--macos) if [ -f "$d/hang" ]; then exec sleep 60; fi; say copy ;;
  fetch*) say fetch ;;
  write*) say write ;;
esac
"#;

    struct Copy {
        dir: PathBuf,
        flow: Flow,
        rx: async_channel::Receiver<Msg>,
    }

    impl Copy {
        /// At "Choose a USB drive" with a 16 GB and an 8 GB drive; the copy needs 15 GB.
        fn new(name: &str, info: &str) -> Copy {
            let dir = scratch(name);
            let helper = dir.join("flash.sh");
            std::fs::write(&helper, COPY_HELPER).unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&helper, std::fs::Permissions::from_mode(0o755)).unwrap();
            }
            for _ in 0..200 {
                match Command::new(&helper).arg("probe").status() {
                    Err(e) if e.raw_os_error() == Some(26) => std::thread::sleep(Duration::from_millis(10)),
                    _ => break,
                }
            }
            let put = |n: &str, s: String| std::fs::write(dir.join(n), s + "\n").unwrap();
            put("info.out", info.to_string());
            put("disks.out", [disk_line("sdb", "Big", 16_000_000_000, true), disk_line("sdc", "Small", 8_000_000_000, true)].join("\n"));
            put("fetch.out", r#"{"event":"fetched","path":"/img","sha256":"ab","version":"1"}"#.into());
            put("copy.out", [r#"{"event":"step","id":"macos","title":"x"}"#, r#"{"event":"progress","done":1,"total":2,"unit":"bytes"}"#, r#"{"event":"macos-fetched","path":"/pack","bytes":2}"#].join("\n"));
            put("write.out", r#"{"event":"done"}"#.into());
            let (tx, rx) = async_channel::unbounded();
            let mut flow = Flow::new(Some(helper), dir.join("cache"), tx);
            flow.elevate = false;
            flow.begin();
            pump(&mut flow, &rx, |f| f.fetch_run != Run::Running);
            flow.go_choose();
            pump(&mut flow, &rx, |f| f.drives_loaded && f.info.is_none());
            Copy { dir, flow, rx }
        }

        fn set(&self, name: &str, text: &str) {
            std::fs::write(self.dir.join(name), format!("{text}\n")).unwrap();
        }

        fn calls(&self, verb: &str) -> Vec<String> {
            std::fs::read_to_string(self.dir.join("calls")).unwrap().lines().filter(|l| l.starts_with(verb)).map(String::from).collect()
        }

        fn wait(&mut self, until: impl Fn(&Flow) -> bool) {
            pump(&mut self.flow, &self.rx, until);
        }

        fn choose(&mut self, id: &str) {
            self.flow.pick(id);
            self.flow.go_confirm();
            self.wait(|f| f.copy_run != Run::Running);
        }

        fn write(&mut self) {
            self.flow.confirm_write("Big 0C41").unwrap();
            self.wait(|f| f.stage == Stage::Done || matches!(f.write_run, Run::Failed(_)));
        }

        fn todays_write(&self) -> String {
            write_args(&Fetched { path: "/img".into(), sha256: "ab".into() }, &disk("sdb", "Big", 16_000_000_000, true)).join(" ")
        }
    }

    impl Drop for Copy {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    const OFFERED: &str = r#"{"event":"macos","available":true,"build":"26C62","download":6000000000,"drive":15000000000}"#;

    #[test]
    fn unticked_passes_todays_arguments() {
        let mut c = Copy::new("unticked", OFFERED);
        assert!(!c.flow.wants_macos && c.flow.macos.is_some());
        c.choose("sdb");
        c.write();
        assert_eq!(c.flow.stage, Stage::Done);
        assert_eq!(c.calls("fetch"), [fetch_args(&c.dir.join("cache")).join(" ")]);
        assert_eq!(c.calls("write"), [c.todays_write()]);
    }

    #[test]
    fn ticked_downloads_the_copy_then_writes_it() {
        let mut c = Copy::new("ticked", OFFERED);
        c.flow.set_wants_macos(true);
        assert_eq!(c.calls("fetch").len(), 1, "ticking alone downloads nothing");
        c.choose("sdb");
        assert_eq!(c.flow.stage, Stage::Confirming);
        assert_eq!(c.calls("fetch")[1], fetch_macos_args(&c.dir.join("cache")).join(" "));
        c.write();
        assert_eq!(c.calls("write"), [c.todays_write() + " --macos /pack"]);
        // unticked again, the downloaded copy stays off the drive
        c.flow.stage = Stage::Choosing;
        c.flow.set_wants_macos(false);
        c.choose("sdb");
        c.write();
        assert_eq!(c.calls("write")[1], c.todays_write());
    }

    #[test]
    fn not_available_and_an_older_helper_offer_nothing() {
        let mut c = Copy::new("unavailable", r#"{"event":"macos","available":false,"build":"","download":0,"drive":0}"#);
        assert!(c.flow.macos.is_none());
        c.flow.set_wants_macos(true);
        assert!(!c.flow.wants_macos);
        let older = Copy::new("older", "");
        older.set("info.code", "2");
        let mut older = older;
        older.flow.asked_macos = false;
        older.flow.go_choose();
        older.wait(|f| f.info.is_none() && !f.disks_running());
        assert!(older.flow.macos.is_none() && older.flow.drives_error.is_none());
        assert_eq!(older.flow.drives.len(), 2);
    }

    #[test]
    fn a_small_drive_is_unusable_only_while_ticked() {
        let mut c = Copy::new("small", OFFERED);
        c.flow.pick("sdc");
        c.flow.set_wants_macos(true);
        assert!(c.flow.picked.is_none(), "a picked drive that became too small is let go");
        c.flow.pick("sdc");
        assert!(c.flow.picked.is_none());
        c.flow.set_wants_macos(false);
        c.choose("sdc");
        assert_eq!(c.flow.stage, Stage::Confirming);
    }

    #[test]
    fn the_new_steps_come_in_order_with_plain_titles() {
        let mut c = Copy::new("order", OFFERED);
        c.set("write.out", &(["write", "readback", "write-macos", "readback-macos", "table"].map(|id| json!({"event":"step","id":id,"title":id}).to_string()).join("\n") + "\n{\"event\":\"done\"}"));
        c.flow.set_wants_macos(true);
        c.choose("sdb");
        assert_eq!(c.flow.copy_act.title(), Some("Downloading macOS"));
        c.write();
        let titles: Vec<&str> = c.flow.write_act.steps.iter().map(|s| s.0.as_str()).collect();
        assert_eq!(titles, ["write", "readback", "Copying macOS to the drive", "Checking the copy", "Finishing the drive"]);
    }

    #[test]
    fn the_download_can_be_cancelled_and_tried_again() {
        let mut c = Copy::new("cancel", OFFERED);
        c.set("hang", "");
        c.flow.set_wants_macos(true);
        c.flow.pick("sdb");
        c.flow.go_confirm();
        assert_eq!(c.flow.copy_run, Run::Running);
        assert!(c.flow.busy());
        c.flow.cancel_copy();
        c.wait(|f| f.copy_run != Run::Running);
        assert_eq!((c.flow.stage, &c.flow.copy_run), (Stage::Choosing, &Run::Idle));
        assert!(c.flow.wants_macos);

        std::fs::remove_file(c.dir.join("hang")).unwrap();
        let good = std::fs::read_to_string(c.dir.join("copy.out")).unwrap();
        c.set("copy.out", r#"{"event":"error","code":"fetch","text":"No connection.","hint":"Try again."}"#);
        c.set("copy.code", "1");
        c.choose("sdb");
        assert!(matches!(&c.flow.copy_run, Run::Failed(f) if f.text == "No connection."));
        c.set("copy.out", &good);
        c.set("copy.code", "0");
        c.flow.start_copy();
        c.wait(|f| f.copy_run != Run::Running);
        assert_eq!(c.flow.stage, Stage::Confirming);
    }

    #[test]
    fn a_failed_copy_keeps_the_helpers_words_and_can_be_written_again() {
        let mut c = Copy::new("copyfail", OFFERED);
        c.set("write.out", &[r#"{"event":"step","id":"write-macos","title":"x"}"#, r#"{"event":"error","code":"macos","text":"The copy of macOS failed.","hint":"The drive is still a good installer."}"#].join("\n"));
        c.set("write.code", "1");
        c.flow.set_wants_macos(true);
        c.choose("sdb");
        c.write();
        assert!(c.flow.copy_write_failed);
        assert!(matches!(&c.flow.write_run, Run::Failed(f) if f.text == "The copy of macOS failed." && f.hint == "The drive is still a good installer."));
        c.flow.confirm_again();
        c.set("write.out", r#"{"event":"done"}"#);
        c.set("write.code", "0");
        c.write();
        assert_eq!(c.flow.stage, Stage::Done);
        assert!(!c.flow.copy_write_failed);
    }

    /// Only the code `macos` says the drive is still a good installer, whichever step it came after.
    #[test]
    fn other_codes_during_the_copy_do_not_call_the_drive_good() {
        for code in ["macos-table", "io", "disk-gone"] {
            let mut c = Copy::new(&format!("code-{code}"), OFFERED);
            c.set("write.out", &[r#"{"event":"step","id":"table","title":"x"}"#.to_string(), json!({"event":"error","code":code,"text":"No.","hint":"Again."}).to_string()].join("\n"));
            c.set("write.code", "1");
            c.flow.set_wants_macos(true);
            c.choose("sdb");
            c.write();
            assert!(matches!(&c.flow.write_run, Run::Failed(f) if f.code == code));
            assert!(!c.flow.copy_write_failed, "{code}");
        }
    }

    #[test]
    fn a_refused_pack_is_downloaded_again_and_never_left_out() {
        let mut c = Copy::new("badpack", OFFERED);
        c.set("write.out", r#"{"event":"error","code":"macos-pack","text":"Bad.","hint":"Again."}"#);
        c.set("write.code", "1");
        c.flow.set_wants_macos(true);
        c.choose("sdb");
        c.write();
        c.flow.confirm_again();
        assert_eq!(c.flow.stage, Stage::Choosing, "not back to a write that would leave the copy out");
        c.wait(|f| f.disks.is_none());
        c.choose("sdb");
        assert_eq!(c.calls("fetch").iter().filter(|l| l.ends_with("--macos")).count(), 2);
    }

    #[test]
    fn drive_sizes_are_the_ones_on_the_box() {
        assert_eq!(sold_size(8_100_000_000), "16 GB");
        assert_eq!(sold_size(15_500_000_000), "16 GB");
        assert_eq!(sold_size(15_600_000_000), "32 GB");
        assert_eq!(round_size(6_400_000_000), "6 GB");
    }

    #[test]
    fn eta_waits_for_ten_seconds_of_data() {
        let mut e = Eta::default();
        e.samples = vec![(0.0, 0.1), (20.0, 0.2)];
        assert_eq!(e.text_at(20.0).as_deref(), Some("about 3 minutes left"));
        assert!(e.text_at(5.0).is_none());
    }
}
