//! Which files of an `.app` need translating, in the order dyld will want them.

use crate::macho::{self, Kind};
use anathema_media::plist_io;
use std::collections::{HashSet, VecDeque};
use std::io;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Phase {
    /// the main executable and everything in the bundle it links at launch
    Launch,
    /// helpers, XPC services, login items
    Helper,
    /// plugins and app extensions
    Plugin,
    /// anything else, such as libraries loaded with dlopen
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub path: PathBuf,
    pub phase: Phase,
}

/// `Contents/MacOS/<CFBundleExecutable>`, falling back to the bundle's name.
pub fn main_executable(app: &Path) -> Option<PathBuf> {
    // a link at any of these could name any file on the disk as the app's program, or have
    // root read one to learn that name
    let linked = |p: &Path| std::fs::symlink_metadata(p).is_ok_and(|m| m.is_symlink());
    let contents = app.join("Contents");
    let (info, macos) = (contents.join("Info.plist"), contents.join("MacOS"));
    if [&contents, &info, &macos].into_iter().any(|p| linked(p)) {
        return None;
    }
    let name = std::fs::read(info)
        .ok()
        .and_then(|b| plist_io::parse_any(&b).ok())
        .and_then(|(v, _)| v.get("CFBundleExecutable").and_then(|n| n.as_str()).map(str::to_owned))
        .or_else(|| app.file_stem().map(|s| s.to_string_lossy().into_owned()))?;
    if name.contains('/') {
        return None;
    }
    let p = macos.join(name);
    (!linked(&p) && p.is_file()).then_some(p)
}

/// Regular files under `dir`. Symlinks are skipped: frameworks use them for aliases, and
/// following one could leave the bundle.
pub fn walk(dir: &Path, out: &mut Vec<PathBuf>) -> io::Result<()> {
    for e in std::fs::read_dir(dir)? {
        let e = e?;
        let t = e.file_type()?;
        if t.is_dir() {
            walk(&e.path(), out)?;
        } else if t.is_file() {
            out.push(e.path());
        }
    }
    Ok(())
}

fn phase_of(rel: &Path) -> Phase {
    let has = |n: &str| rel.components().any(|c| c.as_os_str() == n);
    if has("PlugIns") {
        Phase::Plugin
    } else if has("XPCServices") || has("Helpers") || has("LoginItems") || has("MacOS") {
        Phase::Helper
    } else {
        Phase::Other
    }
}

fn expand(s: &str, exe_dir: &Path, loader_dir: &Path) -> Option<PathBuf> {
    if let Some(r) = s.strip_prefix("@executable_path/") {
        Some(exe_dir.join(r))
    } else {
        s.strip_prefix("@loader_path/").map(|r| loader_dir.join(r))
    }
}

/// The arm64-only files reachable from `main` through bundle-local load commands, `main` first.
fn launch_set(app: &Path, main: &Path) -> Vec<PathBuf> {
    let exe_dir = main.parent().unwrap_or(app).to_path_buf();
    let mut seen = HashSet::new();
    let mut order = vec![];
    let mut todo = VecDeque::from([(main.to_path_buf(), Vec::<PathBuf>::new())]);
    while let Some((file, inherited)) = todo.pop_front() {
        if !seen.insert(file.clone()) {
            continue;
        }
        let Ok(m) = macho::read(&file) else { continue };
        if m.kind != Kind::Arm64Only {
            continue;
        }
        let dir = file.parent().unwrap_or(app).to_path_buf();
        // dyld searches the rpaths of the whole load chain
        let mut rpaths = inherited;
        rpaths.extend(m.info.rpaths.iter().filter_map(|r| expand(r, &exe_dir, &dir)));
        for d in &m.info.dylibs {
            let candidates: Vec<PathBuf> = match d.strip_prefix("@rpath/") {
                Some(r) => rpaths.iter().map(|p| p.join(r)).collect(),
                None => expand(d, &exe_dir, &dir).into_iter().collect(),
            };
            // canonical so that Versions/Current links dedupe and nothing outside the app counts
            if let Some(found) = candidates.iter().find_map(|c| c.canonicalize().ok()) {
                if found.starts_with(app) {
                    todo.push_back((found, rpaths.clone()));
                }
            }
        }
        order.push(file);
    }
    order
}

/// Every arm64-only Mach-O in the bundle, ordered by phase.
pub fn scan(app: &Path) -> io::Result<Vec<Item>> {
    let app = app.canonicalize()?;
    let mut files = vec![];
    let contents = app.join("Contents");
    if std::fs::symlink_metadata(&contents)?.is_symlink() {
        return Ok(vec![]);
    }
    walk(&contents, &mut files)?;
    files.sort();
    let launch = main_executable(&app).map(|m| launch_set(&app, &m)).unwrap_or_default();
    let in_launch: HashSet<&PathBuf> = launch.iter().collect();
    let mut rest = vec![];
    for f in &files {
        // unreadable files are skipped rather than failing the whole app
        if !in_launch.contains(f) && macho::read(f).is_ok_and(|m| m.kind == Kind::Arm64Only) {
            let phase = phase_of(f.strip_prefix(&app).unwrap_or(f));
            rest.push(Item { path: f.clone(), phase });
        }
    }
    rest.sort_by_key(|i| i.phase);
    let mut out: Vec<Item> = launch.iter().map(|p| Item { path: p.clone(), phase: Phase::Launch }).collect();
    out.extend(rest);
    Ok(out)
}
