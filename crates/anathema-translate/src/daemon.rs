//! The translation queue: scan an app, keep the originals, run m27aot, answer status questions.
//!
//! This stage never writes inside an app bundle. Outputs land in `<state>/staging`; installing
//! them in place waits for the trust check and the bundle seal (design, phase 1).

use crate::manifest::{storable, Entry, Manifest, State};
use crate::scan::{self, Phase};
use anathema_media::hash;
use anyhow::{Context, Result};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;

/// We run as root on files users can change: never follow a link swapped in after the scan.
fn copy_no_follow(from: &Path, to: &Path) -> std::io::Result<()> {
    let mut open = std::fs::OpenOptions::new();
    open.read(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::custom_flags(&mut open, libc::O_NOFOLLOW | libc::O_NONBLOCK);
    let mut src = open.open(from)?;
    if !src.metadata()?.is_file() {
        return Err(std::io::Error::other("not a regular file"));
    }
    std::io::copy(&mut src, &mut std::fs::File::create(to)?)?;
    Ok(())
}

pub struct Daemon {
    state: PathBuf,
    translator: PathBuf,
    manifest: Mutex<Manifest>,
}

fn file_sha(p: &Path) -> std::io::Result<String> {
    hash::sha256_reader(std::fs::File::open(p)?, &mut |_| {})
}

impl Daemon {
    pub fn new(state: PathBuf, translator: PathBuf) -> Result<Daemon> {
        std::fs::create_dir_all(state.join("originals"))?;
        std::fs::create_dir_all(state.join("staging"))?;
        std::fs::create_dir_all(state.join("logs"))?;
        let manifest = Manifest::load(&state.join("manifest.tsv"))?;
        Ok(Daemon { state, translator, manifest: Mutex::new(manifest) })
    }

    fn record(&self, file: &Path, entry: Entry) -> Result<()> {
        let mut m = self.manifest.lock().unwrap();
        m.entries.insert(file.to_path_buf(), entry);
        m.save(&self.state.join("manifest.tsv"))?;
        Ok(())
    }

    /// Copies the file into the cache and names it after what was actually copied, so the
    /// hash and the translator's input can't drift apart if the app changes underneath us.
    fn keep_original(&self, file: &Path) -> Result<(String, PathBuf)> {
        let tmp = self.state.join("originals/incoming");
        copy_no_follow(file, &tmp).with_context(|| format!("copy {}", file.display()))?;
        let sha = file_sha(&tmp)?;
        let dst = self.state.join("originals").join(&sha);
        std::fs::rename(&tmp, &dst)?;
        Ok((sha, dst))
    }

    /// One m27aot run (the interface in docs/design/arm64-app-translation.md). `name` is the file's name
    /// in the app: the input here is named by hash, which would make a poor signing identifier.
    fn translate(&self, input: &Path, output: &Path, name: &str) -> Result<()> {
        let tmp = output.with_extension("part");
        let work = output.with_extension("work");
        let report = self.state.join("logs").join(format!("{}.json", output.file_name().unwrap_or_default().to_string_lossy()));
        let run = || format!("run {}", self.translator.display());
        let ident = Command::new(&self.translator).arg("--dump-ident").arg(input).output().with_context(run)?;
        let mut cmd = Command::new(&self.translator);
        cmd.arg(input).arg("-o").arg(&tmp).arg("--work").arg(&work).arg("--report").arg(&report);
        // --name: the input is a blob named by hash, so logs and crash lines need the real name (m27aot #217)
        cmd.args(["--backend", "cranelift", "--name", name]);
        // only an unsigned input needs a name; otherwise m27aot keeps its identifier and entitlements
        if ident.stdout.trim_ascii().is_empty() {
            cmd.arg("--ident").arg(name);
        }
        let out = cmd.output().with_context(run);
        let _ = std::fs::remove_dir_all(&work);
        let out = out?;
        if !out.status.success() {
            let _ = std::fs::remove_file(&tmp);
            let why = match out.status.code() {
                Some(2) => "input not supported",
                Some(3) => "translation failed",
                Some(4) => "out of memory or disk",
                _ => "translator error",
            };
            let err = String::from_utf8_lossy(&out.stderr);
            let tail: Vec<&str> = err.lines().rev().take(5).collect();
            anyhow::bail!("{why} ({}): {}", out.status, tail.into_iter().rev().collect::<Vec<_>>().join(" / "));
        }
        std::fs::rename(&tmp, output)?;
        Ok(())
    }

    /// Translates whatever in `app` isn't translated yet. One failed file doesn't stop the rest.
    pub fn process(&self, app: &Path) -> Result<()> {
        let app = app.canonicalize()?;
        let items = scan::scan(&app)?;
        if items.is_empty() {
            return Ok(());
        }
        let translator = file_sha(&self.translator).with_context(|| format!("translator {}", self.translator.display()))?;
        let mut queue = vec![];
        for item in items {
            if !storable(&item.path) {
                eprintln!("skipped, unusable file name: {:?}", item.path);
                continue;
            }
            let sha = file_sha(&item.path)?;
            let old = self.manifest.lock().unwrap().entries.get(&item.path).cloned();
            // a failure is retried only once the file or the translator changes
            if let Some(e) = &old {
                let done = e.state == State::Failed || (e.state == State::Ready && e.output.is_file());
                if e.input == sha && e.translator == translator && done {
                    continue;
                }
            }
            let entry = Entry {
                app: app.clone(),
                input: sha,
                translator: translator.clone(),
                state: State::Queued,
                output: PathBuf::new(),
            };
            self.record(&item.path, entry.clone())?;
            queue.push((item, entry));
        }
        for (item, mut entry) in queue {
            let result = self.keep_original(&item.path).and_then(|(sha, original)| {
                entry.input = sha;
                entry.output = self.state.join("staging").join(format!("{}-{}", entry.input, &translator[..12]));
                let name = item.path.file_name().unwrap_or_default().to_string_lossy();
                self.translate(&original, &entry.output, &name)
            });
            entry.state = match result {
                Ok(()) => State::Ready,
                Err(e) => {
                    eprintln!("{}: {e:#}", item.path.display());
                    State::Failed
                }
            };
            eprintln!("{} {:?} {}", if entry.state == State::Ready { "translated" } else { "failed" }, item.phase, item.path.display());
            self.record(&item.path, entry)?;
        }
        Ok(())
    }

    /// The answer to `status <main executable>`: `ready <output>`, `working <done> <total>`,
    /// `failed` or `unknown`. Ready means every launch-time file is, not just the executable.
    pub fn status(&self, exe: &Path) -> String {
        let m = self.manifest.lock().unwrap();
        let Some(main) = m.entries.get(exe) else { return "unknown".into() };
        let launch: std::collections::HashSet<PathBuf> = scan::scan(&main.app)
            .map(|items| items.into_iter().filter(|i| i.phase == Phase::Launch).map(|i| i.path).collect())
            .unwrap_or_default();
        let set: Vec<&Entry> =
            m.entries.iter().filter(|(p, e)| e.app == main.app && (*p == exe || launch.contains(*p))).map(|(_, e)| e).collect();
        if set.iter().any(|e| e.state == State::Failed) {
            "failed".into()
        } else if set.iter().all(|e| e.state == State::Ready) {
            format!("ready {}", main.output.display())
        } else {
            format!("working {} {}", set.iter().filter(|e| e.state == State::Ready).count(), set.len())
        }
    }
}
