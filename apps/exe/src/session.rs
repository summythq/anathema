use crate::core;
use crate::events::{Event, MIN_STICK_BYTES};

#[derive(Debug, Clone)]
pub struct CheckItem {
    pub item: String,
    pub name: String,
    pub status: String,
    pub detail: String,
}

#[derive(Debug, Clone)]
pub struct DiskInfo {
    pub id: String,
    pub model: String,
    pub size: u64,
    pub bus: String,
    pub removable: bool,
    pub system: bool,
    pub volumes: Vec<String>,
}

impl DiskInfo {
    pub fn label(&self) -> String {
        if self.model.trim().is_empty() {
            self.id.clone()
        } else {
            self.model.clone()
        }
    }
    pub fn eligible(&self, show_fixed: bool) -> bool {
        !self.system && self.size >= MIN_STICK_BYTES && (self.removable || show_fixed)
    }
}

#[derive(Default)]
pub struct Session {
    pub checks: Vec<CheckItem>,
    pub limitations: Vec<String>,
    pub disks: Vec<DiskInfo>,
    pub license_text: Option<String>,
    pub license_sha: Option<String>,
    pub step: Option<(String, String)>,
    pub progress: Option<(u64, u64, String)>,
    pub logs: Vec<String>,
    pub warns: Vec<String>,
    pub next_steps: Vec<String>,
    pub last_error: Option<(String, String, String)>,
    pub fetched_build: Option<String>,
    pub built_out: Option<String>,
    pub built_user: Option<String>,
    pub report_path: Option<String>,
    pub done: bool,
}

impl Session {
    pub fn apply(&mut self, ev: &Event) {
        match ev {
            Event::Step { id, title } => {
                self.step = Some((id.clone(), title.clone()));
                self.progress = None;
            }
            Event::Progress { done, total, unit } => {
                self.progress = Some((*done, *total, unit.clone()))
            }
            Event::Log { level, text } => self.logs.push(format!("[{level}] {text}")),
            Event::Warn { text } => self.warns.push(text.clone()),
            Event::Error { code, text, hint } => {
                self.last_error = Some((code.clone(), text.clone(), hint.clone()))
            }
            Event::Next { steps } => self.next_steps = steps.clone(),
            Event::Done => self.done = true,
            Event::Check { item, name, status, detail } => self.checks.push(CheckItem {
                item: item.clone(),
                name: name.clone(),
                status: status.clone(),
                detail: detail.clone(),
            }),
            Event::Limitation { text } => self.limitations.push(text.clone()),
            Event::Disk { id, model, size, bus, removable, system, volumes, .. } => {
                self.disks.push(DiskInfo {
                    id: id.clone(),
                    model: model.clone(),
                    size: *size,
                    bus: bus.clone(),
                    removable: *removable,
                    system: *system,
                    volumes: volumes.clone(),
                })
            }
            Event::License { sha256, text } => {
                self.license_sha = Some(sha256.clone());
                self.license_text = Some(text.clone());
            }
            Event::Fetched { build, .. } => self.fetched_build = Some(build.clone()),
            Event::Built { out, user } => {
                self.built_out = Some(out.clone());
                self.built_user = Some(user.clone());
            }
            Event::Report { path, .. } => self.report_path = Some(path.clone()),
        }
    }

    /// The check step blocks Next only when cpu or firmware is unsupported
    /// (unless the user says they're building for a different PC).
    pub fn check_blocks(&self) -> bool {
        self.checks
            .iter()
            .any(|c| (c.item == "cpu" || c.item == "firmware") && c.status == "unsupported")
    }

    pub fn eligible_disks(&self, show_fixed: bool) -> Vec<&DiskInfo> {
        self.disks.iter().filter(|d| d.eligible(show_fixed)).collect()
    }

    /// Re-run `disks` before writing and confirm the target still matches (contract safety rule).
    pub fn disk_unchanged(&self, id: &str, model: &str, size: u64) -> bool {
        self.disks
            .iter()
            .any(|d| d.id == id && d.model == model && d.size == size && !d.system)
    }
}

/// Run one core command, folding its events into a fresh Session view and returning it with the
/// exit code. `on_event` lets a live UI update as events stream in.
pub fn run_phase<F: FnMut(&Event)>(
    core_path: &str,
    args: &[&str],
    password: Option<&str>,
    session: &mut Session,
    mut on_event: F,
) -> std::io::Result<i32> {
    let out = core::run(core_path, args, password, |ev| {
        on_event(ev);
    })?;
    for ev in &out.events {
        session.apply(ev);
    }
    Ok(out.exit_code)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    static ENV_LOCK: Mutex<()> = Mutex::new(());

    fn mock() -> String {
        std::env::var("ANATHEMA_CORE")
            .unwrap_or_else(|_| "/tmp/anx-exe/apps/shared/mock/anathema-core".into())
    }

    // Returns None when the mock binary is not present (e.g. on Windows dev boxes); the caller
    // then skips. The mock integration runs where the mock lives (Linux/CI); the pure-logic tests
    // above cover the decision logic everywhere.
    fn run(scenario: &str, args: &[&str]) -> Option<(Session, i32)> {
        if !std::path::Path::new(&mock()).exists() {
            return None;
        }
        let _g = ENV_LOCK.lock().unwrap();
        std::env::set_var("ANATHEMA_MOCK_SCENARIO", scenario);
        std::env::set_var("ANATHEMA_MOCK_SPEED", "0");
        let mut s = Session::default();
        let code = run_phase(&mock(), args, None, &mut s, |_| {}).expect("run");
        Some((s, code))
    }

    fn disk(id: &str, size: u64, removable: bool, system: bool) -> DiskInfo {
        DiskInfo {
            id: id.into(),
            model: "Model".into(),
            size,
            bus: "usb".into(),
            removable,
            system,
            volumes: vec![],
        }
    }

    #[test]
    fn check_blocks_only_on_cpu_or_firmware_unsupported() {
        let mut s = Session::default();
        s.checks.push(CheckItem { item: "audio".into(), name: "a".into(), status: "unsupported".into(), detail: "".into() });
        assert!(!s.check_blocks(), "an unsupported audio device must not block");
        s.checks.push(CheckItem { item: "cpu".into(), name: "c".into(), status: "unsupported".into(), detail: "".into() });
        assert!(s.check_blocks(), "unsupported cpu must block");
    }

    #[test]
    fn eligibility_rules() {
        let s = {
            let mut s = Session::default();
            s.disks.push(disk("sys", 500_000_000_000, false, true));
            s.disks.push(disk("small", 8_000_000_000, true, false));
            s.disks.push(disk("usb", 64_000_000_000, true, false));
            s.disks.push(disk("fixed", 500_000_000_000, false, false));
            s
        };
        assert_eq!(s.eligible_disks(false).iter().map(|d| d.id.as_str()).collect::<Vec<_>>(), vec!["usb"]);
        let mut ids = s.eligible_disks(true).iter().map(|d| d.id.clone()).collect::<Vec<_>>();
        ids.sort();
        assert_eq!(ids, vec!["fixed", "usb"]);
        assert!(s.disk_unchanged("usb", "Model", 64_000_000_000));
        assert!(!s.disk_unchanged("sys", "Model", 500_000_000_000));
    }

    #[test]
    fn mock_check_ok_does_not_block() {
        let Some((s, code)) = run("ok", &["check"]) else { return; };
        assert_eq!(code, 0);
        assert!(!s.checks.is_empty());
        assert!(!s.check_blocks());
    }

    #[test]
    fn mock_bad_hardware_blocks() {
        let Some((s, _)) = run("bad-hardware", &["check"]) else { return; };
        assert!(s.check_blocks(), "unsupported cpu/firmware must block Next");
    }

    #[test]
    fn mock_disks_eligibility() {
        let Some((s, code)) = run("ok", &["disks"]) else { return; };
        assert_eq!(code, 0);
        let eligible = s.eligible_disks(false);
        assert!(!eligible.is_empty());
        assert!(eligible.iter().all(|d| !d.system && d.size >= MIN_STICK_BYTES && d.removable));
    }

    #[test]
    fn mock_fetch_without_accept_is_license_exit_3() {
        let Some((s, code)) = run("ok", &["fetch", "--cache", "/tmp/anx-c"]) else { return; };
        assert_eq!(code, 3);
        assert!(s.license_text.is_some());
        assert_eq!(s.last_error.as_ref().map(|e| e.0.as_str()), Some("license"));
    }
}
