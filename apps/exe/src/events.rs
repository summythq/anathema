use serde::Deserialize;

#[derive(Debug, Clone, Deserialize)]
pub struct Partition {
    pub id: String,
    pub size: u64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "event", rename_all = "lowercase")]
pub enum Event {
    Step {
        id: String,
        title: String,
    },
    Progress {
        done: u64,
        total: u64,
        unit: String,
    },
    Log {
        level: String,
        text: String,
    },
    Warn {
        text: String,
    },
    Error {
        code: String,
        text: String,
        hint: String,
    },
    Next {
        steps: Vec<String>,
    },
    Done,
    Check {
        item: String,
        name: String,
        status: String,
        detail: String,
    },
    Limitation {
        text: String,
    },
    Disk {
        id: String,
        model: String,
        size: u64,
        bus: String,
        removable: bool,
        system: bool,
        #[serde(default)]
        partitions: Vec<Partition>,
        #[serde(default)]
        volumes: Vec<String>,
    },
    License {
        sha256: String,
        text: String,
    },
    Fetched {
        path: String,
        build: String,
    },
    Built {
        out: String,
        user: String,
    },
    Report {
        path: String,
        files: Vec<String>,
    },
}

pub const MIN_STICK_BYTES: u64 = 30_500_000_000;

impl Event {
    pub fn parse_line(line: &str) -> Option<Event> {
        let t = line.trim();
        if !t.starts_with('{') {
            return None;
        }
        serde_json::from_str::<Event>(t).ok()
    }
}

impl Event {
    pub fn disk_selectable(&self, show_fixed: bool) -> Option<bool> {
        if let Event::Disk { size, removable, system, .. } = self {
            if *system {
                return Some(false);
            }
            Some(*size >= MIN_STICK_BYTES && (*removable || show_fixed))
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_known_events() {
        let lines = [
            r#"{"event":"step","id":"fetch","title":"Download"}"#,
            r#"{"event":"progress","done":5,"total":10,"unit":"bytes"}"#,
            r#"{"event":"error","code":"license","text":"accept it","hint":"rerun with --accept-license"}"#,
            r#"{"event":"next","steps":["reboot","pick the stick"]}"#,
            r#"{"event":"done"}"#,
            r#"{"event":"check","item":"cpu","name":"Ryzen 5 5500","status":"supported","detail":"zen3"}"#,
            r#"{"event":"disk","id":"disk2","model":"SanDisk","size":123000000000,"bus":"usb","removable":true,"system":false,"partitions":[],"volumes":["ANATHEMA"]}"#,
        ];
        let evs: Vec<Event> = lines.iter().filter_map(|l| Event::parse_line(l)).collect();
        assert_eq!(evs.len(), 7);
        assert!(matches!(evs[4], Event::Done));
    }

    #[test]
    fn ignores_unknown_and_nonjson() {
        assert!(Event::parse_line("not json").is_none());
        assert!(Event::parse_line(r#"{"event":"mystery","x":1}"#).is_none());
        // known event with extra unknown fields still parses
        assert!(Event::parse_line(r#"{"event":"done","extra":true}"#).is_some());
    }

    #[test]
    fn disk_safety_rules() {
        let big_usb = Event::Disk { id: "d".into(), model: "m".into(), size: 64_000_000_000, bus: "usb".into(), removable: true, system: false, partitions: vec![], volumes: vec![] };
        let small = Event::Disk { id: "d".into(), model: "m".into(), size: 8_000_000_000, bus: "usb".into(), removable: true, system: false, partitions: vec![], volumes: vec![] };
        let sys = Event::Disk { id: "d".into(), model: "m".into(), size: 500_000_000_000, bus: "nvme".into(), removable: false, system: true, partitions: vec![], volumes: vec![] };
        let fixed = Event::Disk { id: "d".into(), model: "m".into(), size: 500_000_000_000, bus: "sata".into(), removable: false, system: false, partitions: vec![], volumes: vec![] };
        assert_eq!(big_usb.disk_selectable(false), Some(true));
        assert_eq!(small.disk_selectable(false), Some(false));
        assert_eq!(sys.disk_selectable(true), Some(false));
        assert_eq!(fixed.disk_selectable(false), Some(false));
        assert_eq!(fixed.disk_selectable(true), Some(true));
    }
}
