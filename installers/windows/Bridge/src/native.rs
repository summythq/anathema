//! Runs the Windows build of the core directly, with no WSL. The steps mirror wsl.sh.
use crate::wsl::{hex, valid_username};
use crate::{app_data, emit, image, system_binary};
use anyhow::{bail, ensure, Context, Result};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    env,
    ffi::{c_void, OsString},
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    os::windows::{ffi::OsStrExt, fs::OpenOptionsExt, io::AsRawHandle, process::CommandExt},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    ptr::{null, null_mut},
    thread,
    time::Duration,
};
use windows_sys::Win32::{
    Foundation::{CloseHandle, HANDLE},
    Storage::FileSystem::GetDiskFreeSpaceExW,
    System::{
        JobObjects::{
            AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
            SetInformationJobObject, TerminateJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
            JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        },
        SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX},
    },
};

pub const NATIVE_BUNDLE: &str = "anathema-beta1-windows-x86_64.tar.gz";
pub const NATIVE_SHA: &str = "58746a5f245eb8a649dd6e75d03077080b64e606c19917aacd984dd0ce01eed2";
/// SHA-256 of rt/aot.h, the header m27aot was built against. One pin with the WSL path (wsl.rs): the Windows bundle
/// is made from the same Linux bundle, so the two cannot disagree.
pub(crate) const AOT_H_SHA: &str = crate::wsl::AOT_H;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const GIB: u64 = 1 << 30;
const SHARING_VIOLATION: i32 = 32;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Action {
    Probe,
    Cancel,
    License,
    Fetch,
    Build,
}

struct Request<'a> {
    action: Action,
    token: &'a str,
    value: &'a str,
}

fn parse<'a>(args: &[&'a str]) -> Result<Request<'a>> {
    let (action, token, value) = match args {
        ["probe"] => (Action::Probe, "probe", "-"),
        ["cancel", id] if hex(id, 32) => (Action::Cancel, *id, "-"),
        ["license", id] if hex(id, 32) => (Action::License, *id, "-"),
        ["fetch", id, sha] if hex(id, 32) && hex(sha, 64) => (Action::Fetch, *id, *sha),
        ["build", id, user] if hex(id, 32) && valid_username(user) => (Action::Build, *id, *user),
        _ => bail!("Invalid build session, account name or license digest"),
    };
    Ok(Request {
        action,
        token,
        value,
    })
}

fn bundle_path() -> Result<PathBuf> {
    Ok(env::current_exe()?.with_file_name(NATIVE_BUNDLE))
}

/// True only when WSL was asked for explicitly. The native core is the default, and a missing or altered bundle is an
/// error (`BundleError`), never a quiet switch to WSL: a packaging mistake must not ship the WSL path unnoticed.
pub fn wsl_requested() -> bool {
    env::var_os("ANATHEMA_WSL").is_some_and(|v| v == "1")
}

/// The Windows bundle of this package is missing, altered or does not match the compiler header. The UI shows this
/// as "this app is missing some files" (error code `assets`).
#[derive(Debug)]
pub struct BundleError(String);

impl std::fmt::Display for BundleError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for BundleError {}

fn bundle_error(text: &str) -> anyhow::Error {
    BundleError(text.to_string()).into()
}

/// Formula for `--jobs`: one program per core, at most one per 1.2 GiB of RAM.
fn jobs_for(cores: usize, ram_bytes: u64) -> usize {
    let by_ram = (ram_bytes as u128 * 5 / (6 * GIB as u128)) as usize;
    cores.min(by_ram).max(1)
}

fn cores() -> usize {
    thread::available_parallelism().map_or(1, |n| n.get())
}

fn jobs() -> usize {
    let mut mem: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
    mem.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
    let ram = if unsafe { GlobalMemoryStatusEx(&mut mem) } != 0 {
        mem.ullTotalPhys
    } else {
        0
    };
    jobs_for(cores(), ram)
}

fn free_bytes(path: &Path) -> Result<u64> {
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut free = 0u64;
    let ok = unsafe { GetDiskFreeSpaceExW(wide.as_ptr(), &mut free, null_mut(), null_mut()) };
    ensure!(ok != 0, "Windows could not read the free disk space.");
    Ok(free)
}

fn nonempty(path: &Path) -> bool {
    fs::metadata(path).is_ok_and(|m| m.is_file() && m.len() > 0)
}

/// Streams a file through SHA-256. Returns None when `stop` asked to give up between chunks.
fn hash_path(path: &Path, chunk: usize, mut stop: impl FnMut() -> bool) -> Result<Option<String>> {
    let mut file = File::open(path).with_context(|| format!("Cannot read {}", path.display()))?;
    let mut hash = Sha256::new();
    let mut buf = vec![0u8; chunk];
    loop {
        if stop() {
            return Ok(None);
        }
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hash.update(&buf[..n]);
    }
    Ok(Some(format!("{:x}", hash.finalize())))
}

fn command(exe: &Path) -> Command {
    let mut cmd = Command::new(exe);
    cmd.creation_flags(CREATE_NO_WINDOW)
        .env_remove("CPATH")
        .env_remove("C_INCLUDE_PATH")
        .env_remove("CPLUS_INCLUDE_PATH");
    cmd
}

/// A job object whose processes all die when it closes, so m27aot and clang never outlive the bridge.
struct Job(HANDLE);

impl Job {
    fn new() -> Result<Self> {
        unsafe {
            let handle = CreateJobObjectW(null(), null());
            ensure!(!handle.is_null(), "Windows could not create a job object.");
            let job = Job(handle);
            let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            let ok = SetInformationJobObject(
                job.0,
                JobObjectExtendedLimitInformation,
                &info as *const _ as *const c_void,
                std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            );
            ensure!(ok != 0, "Windows could not configure the job object.");
            Ok(job)
        }
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.0) };
    }
}

struct Ctx {
    core: PathBuf,
    assets: PathBuf,
    cache: PathBuf,
    work: PathBuf,
    out: PathBuf,
    cancel: PathBuf,
}

impl Ctx {
    fn cancelled(&self) -> bool {
        self.cancel.exists()
    }

    /// Runs one core phase in its own job object. Returns the exit code, or 130 when cancelled.
    fn phase(&self, exe: &Path, args: &[OsString], stdin: Stdio, stdout: Stdio) -> Result<i32> {
        if self.cancelled() {
            return Ok(130);
        }
        let job = Job::new()?;
        let mut child = command(exe)
            .args(args)
            .stdin(stdin)
            .stdout(stdout)
            .spawn()
            .with_context(|| format!("Cannot start {}", exe.display()))?;
        if unsafe { AssignProcessToJobObject(job.0, child.as_raw_handle() as HANDLE) } == 0 {
            let _ = child.kill();
            let _ = child.wait();
            bail!("Windows could not supervise the build.");
        }
        loop {
            if let Some(status) = child.try_wait()? {
                return Ok(status.code().unwrap_or(1));
            }
            if self.cancelled() {
                unsafe { TerminateJobObject(job.0, 130) };
                let _ = child.wait();
                return Ok(130);
            }
            thread::sleep(Duration::from_millis(250));
        }
    }

    fn core(&self, args: &[OsString], stdin: Stdio, stdout: Stdio) -> Result<i32> {
        self.phase(&self.core, args, stdin, stdout)
    }
}

fn os(items: &[&str]) -> Vec<OsString> {
    items.iter().map(OsString::from).collect()
}

fn clang_major(assets: &Path) -> usize {
    let clang = assets.join("clang").join("bin").join("clang.exe");
    command(&clang)
        .arg("-dumpversion")
        .stdin(Stdio::null())
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| {
            String::from_utf8_lossy(&o.stdout)
                .trim()
                .split('.')
                .next()?
                .parse()
                .ok()
        })
        .unwrap_or(0)
}

/// Unpacks the bundle once into `core\<sha>`. Returns the `anathema-beta1` folder inside it.
fn prepare(bundle: &Path, data: &Path, may_clean: bool) -> Result<PathBuf> {
    let digest = hash_path(bundle, 1 << 20, || false)?.unwrap_or_default();
    if digest != NATIVE_SHA {
        return Err(bundle_error(
            "The bundled Windows core failed its SHA-256 check. Download Anathema again.",
        ));
    }
    let root = data.join("core");
    let dir = root.join(NATIVE_SHA);
    if !dir.join(".ok").is_file() {
        fs::create_dir_all(&root)?;
        let _ = fs::remove_dir_all(&dir);
        let tmp = root.join(format!("{NATIVE_SHA}.tmp-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir(&tmp)?;
        let unpacked = command(&system_binary("tar.exe"))
            .arg("-xzf")
            .arg(bundle)
            .arg("-C")
            .arg(&tmp)
            .stdin(Stdio::null())
            .output()
            .context("Cannot start tar.exe to unpack the bundled core.")?;
        if !unpacked.status.success() {
            let _ = fs::remove_dir_all(&tmp);
            bail!("The bundled core could not be unpacked. Reinstall Anathema.");
        }
        // The marker goes in last, before the rename, so a folder named by the hash is always complete.
        File::create(tmp.join(".ok"))?;
        if fs::rename(&tmp, &dir).is_err() {
            let _ = fs::remove_dir_all(&tmp);
            ensure!(
                dir.join(".ok").is_file(),
                "The bundled core could not be unpacked. Reinstall Anathema."
            );
        }
    }
    if may_clean {
        if let Ok(entries) = fs::read_dir(&root) {
            for entry in entries.flatten() {
                if !entry.file_name().to_string_lossy().starts_with(NATIVE_SHA) {
                    let _ = fs::remove_dir_all(entry.path());
                }
            }
        }
    }
    Ok(dir.join("anathema-beta1"))
}

/// Opens the run lock for the whole run. None means another run owns it.
fn lock(path: &Path) -> Result<Option<File>> {
    match OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .share_mode(0)
        .open(path)
    {
        Ok(file) => Ok(Some(file)),
        Err(e) if e.raw_os_error() == Some(SHARING_VIOLATION) => Ok(None),
        Err(e) => Err(e).context("Cannot open the Anathema run lock"),
    }
}

pub fn run(args: &[&str]) -> Result<i32> {
    let request = parse(args)?;
    let data = app_data()?;
    let runs = data.join("run");
    fs::create_dir_all(&runs)?;
    let cancel = runs.join(format!("cancel-{}", request.token));
    if request.action == Action::Cancel {
        File::create(&cancel)?;
        return Ok(0);
    }
    let result = execute(&request, &bundle_path()?, &data);
    let _ = fs::remove_file(&cancel);
    result
}

fn execute(request: &Request, bundle: &Path, data: &Path) -> Result<i32> {
    if !bundle.is_file() {
        return Err(bundle_error(
            "The Windows core bundle is missing from this package. Download Anathema again.",
        ));
    }
    let runs = data.join("run");
    let (cache, work, out) = (data.join("cache"), data.join("work"), data.join("out"));
    for dir in [&runs, &cache, &work, &out] {
        fs::create_dir_all(dir)?;
    }
    let held = lock(&runs.join("run.lock"))?;
    let busy = held.is_none();
    if busy && matches!(request.action, Action::Fetch | Action::Build) {
        bail!("Another Anathema build is still running.");
    }
    let home = prepare(bundle, data, !busy)?;
    let ctx = Ctx {
        core: home.join("anathema-core.exe"),
        assets: home.join("assets"),
        cache,
        work,
        out,
        cancel: runs.join(format!("cancel-{}", request.token)),
    };
    let checked = command(&ctx.core)
        .arg("check")
        .stdin(Stdio::null())
        .output()
        .context("The core cannot run on this PC.")?;
    if !checked.status.success() {
        let err = &checked.stderr;
        let tail = String::from_utf8_lossy(&err[err.len().saturating_sub(512)..]).into_owned();
        bail!("The core cannot run on this PC. {}", tail.trim());
    }
    let header = hash_path(&ctx.assets.join("rt").join("aot.h"), 1 << 20, || false)?;
    ensure!(
        header.as_deref() == Some(AOT_H_SHA),
        "The compiler header does not match m27aot. Download Anathema again."
    );
    let clang = clang_major(&ctx.assets);
    let terms = runs.join(format!("terms-{}", request.token));
    let result = match request.action {
        Action::Probe => probe(&ctx, data, clang, busy),
        Action::License => {
            let _ = fs::remove_dir_all(&terms);
            fs::create_dir_all(&terms)?;
            let args = [os(&["fetch", "--cache"]), vec![terms.clone().into()]].concat();
            let result = ctx.core(&args, Stdio::null(), Stdio::inherit());
            let _ = fs::remove_dir_all(&terms);
            result
        }
        Action::Fetch => {
            let _ = fs::remove_dir_all(&terms);
            fs::create_dir_all(&terms)?;
            let result = fetch(&ctx, &terms, request.value);
            let _ = fs::remove_dir_all(&terms);
            result
        }
        Action::Build => {
            ensure!(clang >= 17, "The bundled compiler cannot run on this PC.");
            let partial = ctx.out.join(format!("stick-{}.partial", request.token));
            let result = build(&ctx, request, &partial);
            if !matches!(result, Ok(0)) {
                let _ = fs::remove_file(&partial);
            }
            result
        }
        Action::Cancel => Ok(0),
    };
    drop(held);
    result
}

fn probe(ctx: &Ctx, data: &Path, clang: usize, busy: bool) -> Result<i32> {
    let free = free_bytes(data)?;
    let package = ctx.cache.join("InstallAssistant.pkg");
    let cached = match fs::metadata(&package) {
        Ok(m) if m.is_file() && nonempty(&ctx.cache.join("InstallAssistant.sha256")) => m.len(),
        _ => 0,
    };
    emit(json!({
        "event":"probe","free":free,"used":0,"clang":clang,"cached":cached,
        "resume":resumable(ctx),"busy":busy,"mode":"native","cores":cores(),"jobs":jobs()
    }));
    emit(json!({"event":"done"}));
    Ok(0)
}

fn resumable(ctx: &Ctx) -> bool {
    nonempty(&ctx.work.join(".done").join("esp"))
        && nonempty(&ctx.work.join("apfs.img"))
        && nonempty(&ctx.work.join("esp").join("anathema").join("xargs.txt"))
}

fn fetch(ctx: &Ctx, terms: &Path, value: &str) -> Result<i32> {
    // The user approved the displayed text only. Recheck it before the full download.
    let shown = terms.join("terms");
    let args = [os(&["fetch", "--cache"]), vec![ctx.cache.clone().into()]].concat();
    let code = ctx.core(&args, Stdio::null(), Stdio::from(File::create(&shown)?))?;
    if code == 130 {
        return Ok(130);
    }
    if code != 3 {
        std::io::stdout().write_all(&fs::read(&shown)?)?;
        return Ok(1);
    }
    let text = fs::read_to_string(&shown).unwrap_or_default();
    ensure!(
        text.contains(&format!("\"sha256\":\"{value}\"")),
        "Apple’s terms changed. Go back and review them again."
    );
    let args = [
        os(&["fetch", "--accept-license", "--cache"]),
        vec![ctx.cache.clone().into()],
    ]
    .concat();
    let code = ctx.core(&args, Stdio::null(), Stdio::inherit())?;
    if code != 0 {
        return Ok(code);
    }
    let accepted = fs::read_to_string(ctx.cache.join("license-accepted.txt")).unwrap_or_default();
    ensure!(
        accepted.lines().any(|l| l == format!("sha256 {value}")),
        "The license changed during the download. Review it again before building."
    );
    Ok(0)
}

fn build(ctx: &Ctx, request: &Request, partial: &Path) -> Result<i32> {
    let (accepted, expected) = (
        ctx.cache.join("license-accepted.txt"),
        ctx.cache.join("InstallAssistant.sha256"),
    );
    ensure!(
        nonempty(&accepted) && nonempty(&expected),
        "Use the License and Download steps first."
    );
    ensure!(
        fs::symlink_metadata(partial).is_err(),
        "The image file already exists."
    );
    emit(json!({"event":"step","id":"source","title":"Checking the cached installer"}));
    let Some(digest) = hash_path(&ctx.cache.join("InstallAssistant.pkg"), 8 << 20, || {
        ctx.cancelled()
    })?
    else {
        return Ok(130);
    };
    ensure!(
        digest.eq_ignore_ascii_case(fs::read_to_string(&expected)?.trim()),
        "The cached installer failed its checksum."
    );
    let mut args = os(&["build", "--cache"]);
    args.extend([
        ctx.cache.clone().into(),
        "--out".into(),
        ctx.work.clone().into(),
        "--assets".into(),
        ctx.assets.clone().into(),
        "--user".into(),
        request.value.into(),
        "--password-stdin".into(),
        "--jobs".into(),
        jobs().to_string().into(),
    ]);
    let code = ctx.core(&args, Stdio::inherit(), Stdio::inherit())?;
    if code != 0 {
        return Ok(code);
    }
    ensure!(
        fs::symlink_metadata(partial).is_err(),
        "The image file already exists."
    );
    let disk = format!("image:{}", partial.display());
    let mut args = os(&["write-stick", "--disk"]);
    args.extend([
        disk.clone().into(),
        "--confirm".into(),
        disk.into(),
        "--out".into(),
        ctx.work.clone().into(),
    ]);
    let code = ctx.core(&args, Stdio::null(), Stdio::inherit())?;
    if code != 0 {
        return Ok(code);
    }
    image::seal(partial, &ctx.out.join("stick.img"))?;
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn session() -> String {
        format!(
            "{:032x}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        )
    }

    #[test]
    fn a_missing_bundle_is_a_loud_bundle_error() -> Result<()> {
        let dir = env::temp_dir().join(format!("anathema-native-test-{}", session()));
        fs::create_dir_all(&dir)?;
        let request = parse(&["probe"])?;
        let err = execute(&request, &dir.join(NATIVE_BUNDLE), &dir).unwrap_err();
        let _ = fs::remove_dir_all(&dir);
        assert!(err.downcast_ref::<BundleError>().is_some(), "{err:#}");
        assert!(format!("{err:#}").contains("Download Anathema again"));
        Ok(())
    }

    #[test]
    fn an_altered_bundle_is_a_loud_bundle_error() -> Result<()> {
        let dir = env::temp_dir().join(format!("anathema-native-test-{}", session()));
        fs::create_dir_all(&dir)?;
        let bundle = dir.join(NATIVE_BUNDLE);
        fs::write(&bundle, b"not the pinned bundle")?;
        let request = parse(&["probe"])?;
        let err = execute(&request, &bundle, &dir).unwrap_err();
        let _ = fs::remove_dir_all(&dir);
        assert!(err.downcast_ref::<BundleError>().is_some(), "{err:#}");
        Ok(())
    }

    #[test]
    fn only_an_explicit_request_selects_wsl() {
        // set_var is not thread safe, so the cases run in one test
        let saved = env::var_os("ANATHEMA_WSL");
        env::remove_var("ANATHEMA_WSL");
        assert!(!wsl_requested());
        env::set_var("ANATHEMA_WSL", "0");
        assert!(!wsl_requested());
        env::set_var("ANATHEMA_WSL", "1");
        assert!(wsl_requested());
        match saved {
            Some(v) => env::set_var("ANATHEMA_WSL", v),
            None => env::remove_var("ANATHEMA_WSL"),
        }
    }

    #[test]
    fn jobs_follow_cores_and_memory() {
        assert_eq!(jobs_for(16, 16 * GIB), 13);
        assert_eq!(jobs_for(8, 64 * GIB), 8);
        assert_eq!(jobs_for(4, GIB), 1);
        assert_eq!(jobs_for(4, 0), 1);
    }

    #[test]
    fn forbids_shell_input_and_unknown_actions() {
        assert!(run(&["write-image", "disk0"]).is_err());
        assert!(run(&["fetch", "../", "x"]).is_err());
        assert!(run(&["build", &"b".repeat(32), "a && b"]).is_err());
        assert!(run(&["cancel", "..\\x"]).is_err());
        assert!(parse(&["fetch", &"a".repeat(32), "short"]).is_err());
        assert!(parse(&["build", &"b".repeat(32), "1test"]).is_err());
        assert!(parse(&["build", &"b".repeat(32), &"a".repeat(32)]).is_err());
        assert!(parse(&["probe"]).is_ok());
        assert!(parse(&["license", &"c".repeat(32)]).is_ok());
        assert!(parse(&["fetch", &"a".repeat(32), &"d".repeat(64)]).is_ok());
        assert!(parse(&["build", &"b".repeat(32), "Rift_27"]).is_ok());
    }

    #[test]
    fn hashes_in_chunks_and_can_stop() -> Result<()> {
        let path = env::temp_dir().join(format!("anathema-native-hash-{}", session()));
        fs::write(&path, b"abc")?;
        let expected = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        assert_eq!(hash_path(&path, 2, || false)?.as_deref(), Some(expected));
        assert_eq!(hash_path(&path, 2, || true)?, None);
        assert!(nonempty(&path));
        fs::remove_file(&path)?;
        assert!(!nonempty(&path));
        Ok(())
    }

    #[test]
    fn the_run_lock_is_exclusive() -> Result<()> {
        let path = env::temp_dir().join(format!("anathema-native-lock-{}", session()));
        let first = lock(&path)?;
        assert!(first.is_some());
        assert!(lock(&path)?.is_none());
        drop(first);
        assert!(lock(&path)?.is_some());
        fs::remove_file(&path)?;
        Ok(())
    }

    #[test]
    #[ignore = "requires the pinned Windows archive in App, never touches a user's data folder"]
    fn probes_the_real_bundle() -> Result<()> {
        let bundle = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .join("App")
            .join(NATIVE_BUNDLE);
        let data = env::temp_dir().join(format!("Anathema native test {}", session()));
        fs::create_dir(&data)?;
        let request = parse(&["probe"])?;
        let code = execute(&request, &bundle, &data)?;
        assert_eq!(code, 0);
        assert!(data.join("core").join(NATIVE_SHA).join(".ok").is_file());
        fs::remove_dir_all(data)?;
        Ok(())
    }
}
