//! What has been translated, as a TSV file (the design names sqlite; this is enough to start).

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Queued,
    Ready,
    Failed,
}

impl State {
    fn name(self) -> &'static str {
        match self {
            State::Queued => "queued",
            State::Ready => "ready",
            State::Failed => "failed",
        }
    }
    fn from(s: &str) -> State {
        match s {
            "ready" => State::Ready,
            "failed" => State::Failed,
            _ => State::Queued,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub app: PathBuf,
    /// sha256 of the original file
    pub input: String,
    /// sha256 of the translator that made (or will make) the output
    pub translator: String,
    pub state: State,
    pub output: PathBuf,
}

/// Keyed by the original file's path.
#[derive(Debug, Default)]
pub struct Manifest {
    pub entries: BTreeMap<PathBuf, Entry>,
}

/// Paths with tabs or newlines can't be stored in a TSV; the daemon refuses them.
pub fn storable(p: &Path) -> bool {
    p.to_str().is_some_and(|s| !s.contains(['\t', '\n', '\r']))
}

impl Manifest {
    pub fn load(path: &Path) -> io::Result<Manifest> {
        let text = match std::fs::read_to_string(path) {
            Ok(t) => t,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Manifest::default()),
            Err(e) => return Err(e),
        };
        let mut m = Manifest::default();
        for line in text.lines() {
            let f: Vec<&str> = line.split('\t').collect();
            if let [file, app, input, translator, state, output] = f[..] {
                m.entries.insert(
                    file.into(),
                    Entry { app: app.into(), input: input.into(), translator: translator.into(), state: State::from(state), output: output.into() },
                );
            }
        }
        Ok(m)
    }

    /// Written to a temporary file and renamed, so a crash can't leave half a manifest.
    pub fn save(&self, path: &Path) -> io::Result<()> {
        let mut s = String::new();
        for (file, e) in &self.entries {
            let row = [
                file.to_string_lossy().into_owned(),
                e.app.to_string_lossy().into_owned(),
                e.input.clone(),
                e.translator.clone(),
                e.state.name().into(),
                e.output.to_string_lossy().into_owned(),
            ];
            s += &row.join("\t");
            s.push('\n');
        }
        let tmp = path.with_extension("tmp");
        std::fs::write(&tmp, s)?;
        std::fs::rename(&tmp, path)
    }
}
