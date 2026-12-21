//! `disks`: what could take a stick. The disk holding the running OS is marked. Nothing here writes to one.

use crate::ev;
use anyhow::Result;
use serde_json::{json, Value};

#[derive(Debug, Clone, Default)]
pub struct Disk {
    /// "sda", "disk4", "PhysicalDrive2"
    pub id: String,
    pub path: String,
    pub model: String,
    pub size: u64,
    pub bus: String,
    pub removable: bool,
    pub system: bool,
    pub partitions: Vec<Value>,
    pub volumes: Vec<String>,
}

impl Disk {
    fn json(&self) -> Value {
        json!({"id": self.id, "model": self.model, "size": self.size, "bus": self.bus, "removable": self.removable,
               "system": self.system, "partitions": self.partitions, "volumes": self.volumes})
    }
}

pub fn run() -> Result<()> {
    for d in list()? {
        let mut v = d.json();
        v["event"] = "disk".into();
        ev::emit(v);
    }
    Ok(())
}

#[cfg(target_os = "linux")]
pub fn list() -> Result<Vec<Disk>> {
    use std::fs;
    use std::path::Path;
    let read = |p: &Path| fs::read_to_string(p).map(|s| s.trim().to_string()).unwrap_or_default();
    let mounts = fs::read_to_string("/proc/mounts")?;
    // /dev/x -> mount points
    let mounted: Vec<(String, String)> = mounts
        .lines()
        .filter_map(|l| {
            let mut it = l.split_whitespace();
            let (dev, at) = (it.next()?, it.next()?);
            let real = fs::canonicalize(dev).ok()?;
            Some((real.file_name()?.to_string_lossy().into_owned(), at.replace("\\040", " ")))
        })
        .collect();
    let swaps = fs::read_to_string("/proc/swaps").unwrap_or_default();
    // the block devices a name is built from (LVM, md, dm-crypt)
    fn parts_of(name: &str, out: &mut Vec<String>) {
        out.push(name.to_string());
        if let Ok(slaves) = fs::read_dir(format!("/sys/class/block/{name}/slaves")) {
            for s in slaves.flatten() {
                parts_of(&s.file_name().to_string_lossy(), out);
            }
        }
    }
    let mut system = Vec::new();
    for (dev, at) in &mounted {
        if matches!(at.as_str(), "/" | "/boot" | "/boot/efi" | "/usr" | "/home" | "/var") {
            parts_of(dev, &mut system);
        }
    }
    for l in swaps.lines().skip(1) {
        if let Some(n) = l.split_whitespace().next().and_then(|d| d.rsplit('/').next()) {
            parts_of(n, &mut system);
        }
    }
    let mut out = Vec::new();
    for e in fs::read_dir("/sys/block")? {
        let name = e?.file_name().to_string_lossy().into_owned();
        if ["loop", "ram", "zram", "dm-", "md", "sr", "fd"].iter().any(|p| name.starts_with(p)) {
            continue;
        }
        let sys = Path::new("/sys/block").join(&name);
        let size = read(&sys.join("size")).parse::<u64>().unwrap_or(0) * 512;
        if size == 0 {
            continue;
        }
        let link = fs::canonicalize(&sys).map(|p| p.display().to_string()).unwrap_or_default();
        let bus = if link.contains("/usb") {
            "usb"
        } else if name.starts_with("nvme") {
            "nvme"
        } else if name.starts_with("mmcblk") {
            "sd"
        } else if link.contains("/ata") {
            "sata"
        } else if link.contains("/virtio") {
            "virtio"
        } else {
            "other"
        };
        let mut d = Disk {
            id: name.clone(),
            path: format!("/dev/{name}"),
            model: format!("{} {}", read(&sys.join("device/vendor")), read(&sys.join("device/model"))).trim().to_string(),
            size,
            bus: bus.into(),
            removable: bus == "usb" || bus == "sd" || read(&sys.join("removable")) == "1",
            ..Default::default()
        };
        let mut names = vec![name.clone()];
        for p in fs::read_dir(&sys)?.flatten() {
            let pn = p.file_name().to_string_lossy().into_owned();
            if pn.starts_with(&name) && p.path().join("partition").exists() {
                let ps = read(&p.path().join("size")).parse::<u64>().unwrap_or(0) * 512;
                d.partitions.push(json!({"id": pn, "size": ps}));
                names.push(pn);
            }
        }
        for n in &names {
            d.system |= system.contains(n);
            d.volumes.extend(mounted.iter().filter(|(m, _)| m == n).map(|(_, at)| at.clone()));
        }
        out.push(d);
    }
    out.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(out)
}

#[cfg(not(target_os = "linux"))]
pub fn list() -> Result<Vec<Disk>> {
    anyhow::bail!("listing disks is not supported on this system")
}
