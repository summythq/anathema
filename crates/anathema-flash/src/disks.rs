//! What could take the image. The listing only reports facts; `safety` decides what may be written.
//! The disk holding the running OS is marked `system` and is never written.

use crate::identity::{self, Identity};
use serde_json::{json, Value};
use std::process::Command;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Disk {
    /// "sda", "disk4", "PhysicalDrive2": what a person sees and the app passes back as `--disk`
    pub id: String,
    /// what is opened for writing, a path that belongs to the drive and not to its name where the system has one:
    /// `/dev/disk/by-diskseq/17`, the device interface path (Windows); macOS looks it up (`identity::path_of`)
    pub path: String,
    pub model: String,
    pub size: u64,
    /// "usb", "sd", "nvme", "sata", "virtio", "other"
    pub bus: String,
    /// a USB drive or card, not a disk inside the machine
    pub removable: bool,
    /// holds the running system, is mounted as / or /boot, holds swap, or could not be shown not to
    pub system: bool,
    /// see `identity`: empty when the drive or the system does not say
    pub serial: String,
    pub attachment: String,
    pub partitions: Vec<Value>,
    /// where its volumes are mounted
    pub volumes: Vec<String>,
    /// names of volumes that are not mounted
    pub labels: Vec<String>,
}

impl Disk {
    /// What the drive is called: the model, or the id when the model is empty.
    pub fn display_name(&self) -> String {
        let m = self.model.trim();
        if m.is_empty() {
            self.id.clone()
        } else {
            m.to_string()
        }
    }

    pub fn identity(&self) -> Identity {
        Identity { serial: self.serial.clone(), attachment: self.attachment.clone(), size: self.size, model: self.model.clone() }
    }

    pub fn json(&self) -> Value {
        let volumes: Vec<&String> = self.volumes.iter().chain(&self.labels).collect();
        json!({"id": self.id, "model": self.model, "size": self.size, "bus": self.bus, "removable": self.removable,
               "system": self.system, "partitions": self.partitions, "volumes": volumes,
               "serial": self.serial, "identity": identity::token(&self.serial, &self.attachment)})
    }
}

#[allow(dead_code)]
fn output(cmd: &str, args: &[&str]) -> Result<Vec<u8>, String> {
    let o = Command::new(cmd).args(args).output().map_err(|e| format!("running {cmd}: {e}"))?;
    if !o.status.success() {
        return Err(format!("{cmd} failed: {}", String::from_utf8_lossy(&o.stderr).trim()));
    }
    Ok(o.stdout)
}

#[cfg(target_os = "linux")]
pub fn list() -> Result<Vec<Disk>, String> {
    use std::fs;
    use std::path::Path;
    let read = |p: &Path| fs::read_to_string(p).map(|s| s.trim().to_string()).unwrap_or_default();
    let mounts = fs::read_to_string("/proc/mounts").map_err(|e| format!("reading /proc/mounts: {e}"))?;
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
        if matches!(at.as_str(), "/" | "/boot" | "/boot/efi" | "/usr" | "/home" | "/var" | "/run/live/medium" | "/cdrom") {
            parts_of(dev, &mut system);
        }
    }
    for l in swaps.lines().skip(1) {
        if let Some(n) = l.split_whitespace().next().and_then(|d| d.rsplit('/').next()) {
            parts_of(n, &mut system);
        }
    }
    // partition -> volume name; udev writes a space as \x20
    let labels: Vec<(String, String)> = fs::read_dir("/dev/disk/by-label")
        .map(|d| d.flatten().filter_map(|e| Some((fs::canonicalize(e.path()).ok()?.file_name()?.to_string_lossy().into_owned(), e.file_name().to_string_lossy().replace("\\x20", " ")))).collect())
        .unwrap_or_default();
    let mut out = Vec::new();
    for e in fs::read_dir("/sys/block").map_err(|e| e.to_string())? {
        let name = e.map_err(|e| e.to_string())?.file_name().to_string_lossy().into_owned();
        if ["loop", "ram", "zram", "dm-", "md", "sr", "fd"].iter().any(|p| name.starts_with(p)) {
            continue;
        }
        let sys = Path::new("/sys/block").join(&name);
        let is = identity::of_sysfs(&sys);
        if is.size == 0 {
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
            path: identity::path_of(Path::new("/dev/disk"), &name, &is),
            model: is.model,
            size: is.size,
            bus: bus.into(),
            // only a USB drive or card counts: the kernel's `removable` flag is also set for some internal bays
            removable: bus == "usb" || bus == "sd",
            serial: is.serial,
            attachment: is.attachment,
            ..Default::default()
        };
        let mut names = vec![name.clone()];
        for p in fs::read_dir(&sys).map_err(|e| e.to_string())?.flatten() {
            let pn = p.file_name().to_string_lossy().into_owned();
            if pn.starts_with(&name) && p.path().join("partition").exists() {
                let ps = read(&p.path().join("size")).parse::<u64>().unwrap_or(0) * 512;
                d.partitions.push(json!({"id": pn, "size": ps}));
                names.push(pn);
            }
        }
        for n in &names {
            d.system |= system.contains(n);
            let at: Vec<String> = mounted.iter().filter(|(m, _)| m == n).map(|(_, at)| at.clone()).collect();
            if at.is_empty() {
                d.labels.extend(labels.iter().filter(|(p, _)| p == n).map(|(_, l)| l.clone()));
            }
            d.volumes.extend(at);
        }
        out.push(d);
    }
    out.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(out)
}

/// What `diskutil` calls the drive ("disk4").
#[cfg(target_os = "macos")]
pub fn media_name(id: &str) -> Result<String, String> {
    let v = plist::Value::from_reader(std::io::Cursor::new(output("/usr/sbin/diskutil", &["info", "-plist", id])?)).map_err(|e| format!("reading diskutil: {e}"))?;
    Ok(v.as_dictionary().and_then(|d| d.get("MediaName")).and_then(plist::Value::as_string).unwrap_or_default().to_string())
}

#[cfg(target_os = "macos")]
pub fn list() -> Result<Vec<Disk>, String> {
    use plist::Value as P;
    let plist = |args: &[&str]| -> Result<P, String> {
        P::from_reader(std::io::Cursor::new(output("/usr/sbin/diskutil", args)?)).map_err(|e| format!("reading diskutil: {e}"))
    };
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
    let attached = identity::attached()?;
    let mut out = Vec::new();
    for w in arr(&plist(&["list", "-plist", "physical"])?, "AllDisksAndPartitions") {
        let id = s(&w, "DeviceIdentifier");
        let info = plist(&["info", "-plist", &id])?;
        let bus = s(&info, "BusProtocol").to_lowercase();
        let mut d = Disk {
            id: id.clone(),
            path: format!("/dev/r{id}"),
            model: s(&info, "MediaName"),
            size: n(&info, "TotalSize"),
            removable: b(&info, "RemovableMediaOrExternalDevice") && !b(&info, "Internal") && (bus == "usb" || bus == "secure digital" || bus == "sd"),
            bus,
            system: system.contains(&id) || b(&info, "SystemImage"),
            ..Default::default()
        };
        if let Some(m) = attached.iter().find(|m| m.name == id) {
            (d.serial, d.attachment) = (m.serial.clone(), format!("{:x}", m.entry));
        }
        for p in arr(&w, "Partitions") {
            d.partitions.push(json!({"id": s(&p, "DeviceIdentifier"), "size": n(&p, "Size")}));
            let (m, name) = (s(&p, "MountPoint"), s(&p, "VolumeName"));
            if !m.is_empty() {
                d.volumes.push(m);
            } else if !name.is_empty() {
                d.labels.push(name);
            }
        }
        out.push(d);
    }
    Ok(out)
}

#[cfg(windows)]
pub fn list() -> Result<Vec<Disk>, String> {
    const SCRIPT: &str = "$ErrorActionPreference='Stop'; [Console]::OutputEncoding=[Text.Encoding]::UTF8; \
        ConvertTo-Json -Depth 4 -Compress -InputObject @(Get-Disk | ForEach-Object { $d=$_; \
        $p=@(Get-Partition -DiskNumber $d.Number -ErrorAction SilentlyContinue); [pscustomobject]@{ \
        n=$d.Number; path=$d.Path; model=$d.FriendlyName; size=$d.Size; bus=[string]$d.BusType; system=($d.IsSystem -or $d.IsBoot); \
        parts=@($p | ForEach-Object { [pscustomobject]@{id=[string]$_.PartitionNumber; size=$_.Size; letter=[string]$_.DriveLetter; \
        name=$(if (@('USB','SD','MMC') -contains [string]$d.BusType) { [string](Get-Volume -Partition $_ -ErrorAction SilentlyContinue).FileSystemLabel } else { '' })} }) } })";
    let raw = output(&crate::platform::system_exe("WindowsPowerShell\\v1.0\\powershell.exe"), &["-NoProfile", "-NonInteractive", "-Command", SCRIPT])?;
    let raw = String::from_utf8_lossy(&raw);
    let raw = raw.trim().trim_start_matches('\u{feff}');
    // a single disk comes out as an object, none as nothing
    let v: Value = if raw.is_empty() { json!([]) } else { serde_json::from_str(raw).map_err(|e| format!("reading the disk list from PowerShell: {e}"))? };
    let items: Vec<Value> = match v {
        Value::Array(a) => a,
        o @ Value::Object(_) => vec![o],
        _ => vec![],
    };
    let mut out = Vec::new();
    for d in &items {
        let num = d["n"].as_u64().ok_or("a disk without a number")?;
        let bus = d["bus"].as_str().unwrap_or_default().to_lowercase();
        let mut disk = Disk {
            id: format!("PhysicalDrive{num}"),
            // the device interface path, which has the drive's own id in it; the number is given to the next drive
            path: d["path"].as_str().unwrap_or_default().to_string(),
            model: d["model"].as_str().unwrap_or_default().to_string(),
            size: d["size"].as_u64().unwrap_or(0),
            removable: bus == "usb" || bus == "sd" || bus == "mmc",
            bus,
            // when the answer is missing the disk counts as the system's
            system: d["system"].as_bool().unwrap_or(true),
            ..Default::default()
        };
        // a drive that does not answer, or not as PowerShell described it, stays unidentified and is refused
        if let Ok(is) = identity::of_path(&disk.path) {
            if is.size == disk.size {
                (disk.serial, disk.attachment, disk.model) = (is.serial, is.attachment, is.model);
            }
        }
        let parts: Vec<Value> = match &d["parts"] {
            Value::Array(a) => a.clone(),
            o @ Value::Object(_) => vec![o.clone()],
            _ => vec![],
        };
        for p in &parts {
            disk.partitions.push(json!({"id": p["id"], "size": p["size"]}));
            let l = p["letter"].as_str().unwrap_or_default().trim_matches('\0');
            let name = p["name"].as_str().unwrap_or_default();
            if !l.is_empty() {
                disk.volumes.push(format!("{l}: {name}").trim_end().to_string());
            } else if !name.is_empty() {
                disk.labels.push(name.into());
            }
        }
        out.push(disk);
    }
    Ok(out)
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
pub fn list() -> Result<Vec<Disk>, String> {
    Err("listing drives is not supported on this system".into())
}

/// Unmounts what is mounted of `d` (Linux, macOS), so that it can be opened for writing. Goes by name, so it must do no
/// harm to a drive that just took the name over: it erases nothing. On Windows the volumes are let go through the open
/// handle instead (`platform::clear`).
pub fn release(d: &Disk) -> Result<(), String> {
    #[cfg(target_os = "linux")]
    for at in &d.volumes {
        output("umount", &[at]).map_err(|e| format!("unmounting {at}: {e}"))?;
    }
    #[cfg(target_os = "macos")]
    output("/usr/sbin/diskutil", &["unmountDisk", &format!("/dev/{}", d.id)])?;
    let _ = d;
    Ok(())
}
