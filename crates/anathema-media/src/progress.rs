//! Progress of long media work (extraction, compression, the volume write), for a program that shows it: it sets a
//! callback once; everything here reports through it, and does nothing when none is set.

use std::sync::RwLock;

type Hook = Box<dyn Fn(&str, u64, u64, &'static str) + Send + Sync>;
static HOOK: RwLock<Option<Hook>> = RwLock::new(None);

/// `f(stage, done, total, unit)` gets every report.
pub fn set(f: impl Fn(&str, u64, u64, &'static str) + Send + Sync + 'static) {
    *HOOK.write().unwrap() = Some(Box::new(f));
}

/// `done` of `total` `unit`s of `stage` (callers report a few times a second at most).
pub fn report(stage: &str, done: u64, total: u64, unit: &'static str) {
    if let Some(h) = HOOK.read().unwrap().as_ref() {
        h(stage, done, total, unit);
    }
}
