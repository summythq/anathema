//! Per-part verdicts from anathema-hwdb for the items the core's `check` found.
//!
//! The core's `check` events carry a display name like "Intel HD Graphics 4600 [8086:0412]". When the name has a
//! `[vvvv:dddd]` id, hwdb says what its database knows about that device (exact id first, then the class of the item).

use crate::widgets::Verdict;
use anathema_hwdb::{Compat, Db, Detected, PartVerdict};
use serde_json::Value;

pub fn load() -> Compat {
    anathema_hwdb::compat::build(&Db::embedded())
}

/// "[8086:0412]" -> (0x8086, 0x0412)
fn bracket_id(name: &str) -> Option<(u16, u16)> {
    let start = name.rfind('[')?;
    let end = name[start..].find(']')? + start;
    let (v, d) = name[start + 1..end].split_once(':')?;
    (v.len() == 4 && d.len() == 4).then_some(())?;
    Some((u16::from_str_radix(v, 16).ok()?, u16::from_str_radix(d, 16).ok()?))
}

/// The PCI class prefix an item stands for, so a device with no id entry still lands on a generic class rule.
fn item_class(item: &str) -> Option<&'static str> {
    Some(match item {
        "gpu" => "0300",
        "usb" => "0c03",
        "network" => "0200",
        "audio" => "0403",
        "storage" => "0106",
        _ => return None,
    })
}

/// The chip and the note for a part, straight from the hwdb verdict. The note is shown verbatim.
pub fn display(pv: &PartVerdict) -> (Verdict, String) {
    let v = match pv.verdict.as_str() {
        "supported" => Verdict::Works,
        "partial" => Verdict::Partly,
        "untested" => Verdict::Unknown,
        _ => Verdict::NotYet,
    };
    (v, pv.note.clone())
}

/// A hwdb verdict for one `check` event, if it names a PCI device.
pub fn for_check(c: &Compat, ev: &Value) -> Option<PartVerdict> {
    let item = ev.get("item")?.as_str()?;
    let name = ev.get("name")?.as_str()?;
    if item == "cpu" {
        let (vendor, family, model) = host_cpu()?;
        return Some(c.verdict(&Detected::Cpu { vendor, family, model, name: Some(name.to_string()) }));
    }
    let (vendor, device) = bracket_id(name)?;
    let d = Detected::Pci { vendor, device, subsys: None, class: item_class(item).map(String::from), name: Some(name.to_string()) };
    Some(c.verdict(&d))
}

/// Vendor, family and model of the first logical cpu, as /proc/cpuinfo has them.
/// The mock run reports the Haswell the canned check events describe, so pictures do not depend on the machine.
fn host_cpu() -> Option<(String, u32, u32)> {
    if let Some(sc) = std::env::var_os("ANATHEMA_MOCK_SCENARIO") {
        // bad-hardware describes a Pentium 4
        return Some(if sc == "bad-hardware" { ("GenuineIntel".into(), 15, 2) } else { ("GenuineIntel".into(), 6, 60) });
    }
    let info = std::fs::read_to_string("/proc/cpuinfo").ok()?;
    let field = |k: &str| info.lines().find(|l| l.starts_with(k)).and_then(|l| l.split(':').nth(1)).map(|v| v.trim().to_string());
    Some((field("vendor_id")?, field("cpu family")?.parse().ok()?, field("model")?.parse().ok()?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn id_in_brackets() {
        assert_eq!(bracket_id("Intel HD Graphics 4600 [8086:0412]"), Some((0x8086, 0x0412)));
        assert_eq!(bracket_id("UEFI"), None);
        assert_eq!(bracket_id("Something [abc]"), None);
    }

    #[test]
    fn verdict_for_a_check_event() {
        let c = load();
        let v = for_check(&c, &json!({"event": "check", "item": "network", "name": "Intel I217-LM [8086:153a]"})).unwrap();
        assert_eq!(v.kext.as_deref(), Some("net.summyt.anathema.gbe"));
        assert!(for_check(&c, &json!({"event": "check", "item": "memory", "name": "15.9 GB"})).is_none());
    }
}
