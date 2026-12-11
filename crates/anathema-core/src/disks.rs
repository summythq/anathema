//! `disks`: what could take a stick. The disk holding the running OS is marked and never written.

use crate::ev;
use anyhow::{Context, Result};
use serde_json::{json, Value};
use std::process::Command;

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

fn output(cmd: &str, args: &[&str]) -> Result<Vec<u8>> {
    let o = Command::new(cmd).args(args).output().with_context(|| format!("running {cmd}"))?;
    anyhow::ensure!(o.status.success(), "{cmd} failed: {}", String::from_utf8_lossy(&o.stderr).trim());
    Ok(o.stdout)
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

#[cfg(target_os = "macos")]
pub fn list() -> Result<Vec<Disk>> {
    use plist::Value as P;
    let plist = |args: &[&str]| -> Result<P> { Ok(P::from_reader(std::io::Cursor::new(output("/usr/sbin/diskutil", args)?))?) };
    let s = |v: &P, k: &str| v.as_dictionary().and_then(|d| d.get(k)).and_then(P::as_string).unwrap_or_default().to_string();
    let n = |v: &P, k: &str| v.as_dictionary().and_then(|d| d.get(k)).and_then(P::as_unsigned_integer).unwrap_or(0);
    let b = |v: &P, k: &str| v.as_dictionary().and_then(|d| d.get(k)).and_then(P::as_boolean).unwrap_or(false);
    let arr = |v: &P, k: &str| v.as_dictionary().and_then(|d| d.get(k)).and_then(P::as_array).cloned().unwrap_or_default();
    let root = plist(&["info", "-plist", "/"])?;
    let mut system = vec![s(&root, "ParentWholeDisk")];
    for store in arr(&root, "APFSPhysicalStores") {
        let id = s(&store, "APFSPhysicalStore");
        system.push(id.trim_start_matches("disk").split('s').next().map(|x| format!("disk{x}")).unwrap_or_default());
    }
    let mut out = Vec::new();
    for w in arr(&plist(&["list", "-plist", "physical"])?, "AllDisksAndPartitions") {
        let id = s(&w, "DeviceIdentifier");
        let info = plist(&["info", "-plist", &id])?;
        let mut d = Disk {
            id: id.clone(),
            path: format!("/dev/r{id}"),
            model: s(&info, "MediaName"),
            size: n(&info, "TotalSize"),
            bus: s(&info, "BusProtocol").to_lowercase(),
            removable: b(&info, "RemovableMediaOrExternalDevice") && !b(&info, "Internal"),
            system: system.contains(&id),
            ..Default::default()
        };
        for p in arr(&w, "Partitions") {
            d.partitions.push(json!({"id": s(&p, "DeviceIdentifier"), "size": n(&p, "Size")}));
            let m = s(&p, "MountPoint");
            if !m.is_empty() {
                d.volumes.push(m);
            }
        }
        out.push(d);
    }
    Ok(out)
}

#[cfg(windows)]
pub fn list() -> Result<Vec<Disk>> {
    const SCRIPT: &str = "$ErrorActionPreference='Stop'; [Console]::OutputEncoding=[Text.Encoding]::UTF8; \
        ConvertTo-Json -Depth 4 -Compress -InputObject @(Get-Disk | ForEach-Object { $d=$_; \
        $p=@(Get-Partition -DiskNumber $d.Number -ErrorAction SilentlyContinue); [pscustomobject]@{ \
        n=$d.Number; model=$d.FriendlyName; size=$d.Size; bus=[string]$d.BusType; system=($d.IsSystem -or $d.IsBoot); \
        parts=@($p | ForEach-Object { [pscustomobject]@{id=[string]$_.PartitionNumber; size=$_.Size; letter=[string]$_.DriveLetter} }) } })";
    let raw = output("powershell.exe", &["-NoProfile", "-NonInteractive", "-Command", SCRIPT])?;
    let v: Value = serde_json::from_slice(&raw).context("reading the disk list from PowerShell")?;
    let mut out = Vec::new();
    for d in v.as_array().into_iter().flatten() {
        let num = d["n"].as_u64().context("disk without a number")?;
        let bus = d["bus"].as_str().unwrap_or_default().to_lowercase();
        let mut disk = Disk {
            id: format!("PhysicalDrive{num}"),
            path: format!("\\\\.\\PhysicalDrive{num}"),
            model: d["model"].as_str().unwrap_or_default().to_string(),
            size: d["size"].as_u64().unwrap_or(0),
            removable: bus == "usb" || bus == "sd" || bus == "mmc",
            bus,
            system: d["system"].as_bool().unwrap_or(true),
            ..Default::default()
        };
        for p in d["parts"].as_array().into_iter().flatten() {
            disk.partitions.push(json!({"id": p["id"], "size": p["size"]}));
            let l = p["letter"].as_str().unwrap_or_default().trim_matches('\0');
            if !l.is_empty() {
                disk.volumes.push(format!("{l}:"));
            }
        }
        out.push(disk);
    }
    Ok(out)
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
pub fn list() -> Result<Vec<Disk>> {
    anyhow::bail!("listing disks is not supported on this system")
}

/// Unmounts everything on `d` so that its sectors can be overwritten.
pub fn release(d: &Disk) -> Result<()> {
    if cfg!(target_os = "linux") {
        for at in &d.volumes {
            output("umount", &[at]).with_context(|| format!("unmounting {at}"))?;
        }
    } else if cfg!(target_os = "macos") {
        output("/usr/sbin/diskutil", &["unmountDisk", &format!("/dev/{}", d.id)])?;
    } else if cfg!(windows) && !d.partitions.is_empty() {
        let n = d.id.trim_start_matches("PhysicalDrive");
        let script = format!("$ErrorActionPreference='Stop'; Clear-Disk -Number {n} -RemoveData -RemoveOEM -Confirm:$false");
        output("powershell.exe", &["-NoProfile", "-NonInteractive", "-Command", &script])?;
    }
    Ok(())
}
