//! What could take the image. The listing only reports facts; `safety` decides what may be written.
//! The disk holding the running OS is marked `system` and is never written.

use crate::identity::{self, Identity};
use serde_json::{json, Value};
use std::io::Read;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Disk {
    /// "sda", "disk4", "PhysicalDrive2": what a person sees and the app passes back as `--disk`
    pub id: String,
    /// what is opened for writing, a path that belongs to the drive and not to its name where the system has one:
    /// `/dev/disk/by-diskseq/17`, the device interface path (Windows); macOS looks it up (`identity::path_of`)
    pub path: String,
    pub model: String,
    pub size: u64,
    /// logical sector size, 0 when the system does not say (only the copy of macOS needs it)
    pub sector: u64,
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
    /// partitions with no name we can read: said beside the names of the others, so that "EFI" is never all a person sees
    pub unnamed: usize,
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
        let mut volumes: Vec<String> = self.volumes.iter().chain(&self.labels).cloned().collect();
        // without any name the apps say so themselves, from the number of partitions
        if !volumes.is_empty() && self.unnamed > 0 {
            volumes.push(format!("and {} more that may hold files", self.unnamed));
        }
        json!({"id": self.id, "model": self.model, "size": self.size, "bus": self.bus, "removable": self.removable,
               "system": self.system, "partitions": self.partitions, "volumes": volumes,
               "serial": self.serial, "identity": identity::token(&self.serial, &self.attachment)})
    }
}

/// Windows gives a chip soldered to the mainboard (eMMC) the bus of a card, so a card has to say itself that its medium can
/// be taken out. No answer counts as a drive inside the computer.
#[cfg(any(windows, test))]
fn may_be_offered(bus: &str, removable_media: impl Fn() -> Option<bool>) -> bool {
    bus == "usb" || (matches!(bus, "sd" | "mmc") && removable_media() == Some(true))
}

#[allow(dead_code)]
pub(crate) fn output(cmd: &str, args: &[&str]) -> Result<Vec<u8>, String> {
    output_within(cmd, args, ANSWER_WITHIN)
}

/// How long a system tool gets. They answer in a second or two, but wait for good when the system's own disk service is
/// stuck (seen on a Mac on which another app's unmount hung), and the apps would then look for drives for ever.
const ANSWER_WITHIN: Duration = Duration::from_secs(60);

// The first time, a Mac asks the person whether the app may look at a removable volume, and the tools wait for that.
#[cfg(target_os = "macos")]
const NO_ANSWER: &str = "the system does not answer. If your Mac asks whether Anathema may access files on a removable volume, choose Allow and look again. If it doesn't ask, restart the Mac";
#[cfg(not(target_os = "macos"))]
const NO_ANSWER: &str = "the system does not answer. Restart the computer, then try again";

pub(crate) fn output_within(cmd: &str, args: &[&str], limit: Duration) -> Result<Vec<u8>, String> {
    let mut c = Command::new(cmd);
    c.args(args);
    answer_of(c, cmd, limit)
}

/// What a tool that was made ready says, given up after `limit`.
pub(crate) fn answer_of(mut c: Command, cmd: &str, limit: Duration) -> Result<Vec<u8>, String> {
    let run = |e: std::io::Error| format!("running {cmd}: {e}");
    let mut child = c.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().map_err(run)?;
    // read on the side, so that a long answer does not fill the pipe and stop the tool
    let read = |mut from: Box<dyn Read + Send>| {
        std::thread::spawn(move || {
            let mut all = Vec::new();
            from.read_to_end(&mut all).map(|_| all)
        })
    };
    let out = read(Box::new(child.stdout.take().expect("piped")));
    let err = read(Box::new(child.stderr.take().expect("piped")));
    let end = Instant::now() + limit;
    let status = loop {
        if let Some(s) = child.try_wait().map_err(run)? {
            break s;
        }
        if Instant::now() >= end {
            let _ = child.kill();
            return Err(NO_ANSWER.into());
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    let gone = |_| format!("reading what {cmd} says failed");
    let out = out.join().map_err(gone)?.map_err(run)?;
    if !status.success() {
        let err = err.join().map_err(gone)?.map_err(run)?;
        return Err(format!("{cmd} failed: {}", String::from_utf8_lossy(&err).trim()));
    }
    Ok(out)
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
            sector: read(&sys.join("queue/logical_block_size")).parse().unwrap_or(0),
            bus: bus.into(),
            // only a USB drive or card counts: the kernel's `removable` flag is also set for some internal bays
            // and only a card: an eMMC chip on the mainboard has the same name (mmcblk)
            removable: bus == "usb" || (bus == "sd" && read(&sys.join("device/type")).starts_with("SD")),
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
                let named = d.labels.len();
                d.labels.extend(labels.iter().filter(|(p, _)| p == n).map(|(_, l)| l.clone()));
                d.unnamed += usize::from(*n != name && d.labels.len() == named);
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
    // An APFS partition has no name of its own: its volumes are listed under another disk, which names the partition.
    // Only for the text on the screen, so a failure here is no reason to list nothing.
    let mut apfs: Vec<(String, String)> = Vec::new();
    for c in plist(&["list", "-plist"]).map(|l| arr(&l, "AllDisksAndPartitions")).unwrap_or_default() {
        for store in arr(&c, "APFSPhysicalStores") {
            apfs.extend(arr(&c, "APFSVolumes").iter().map(|v| (s(&store, "DeviceIdentifier"), s(v, "VolumeName"))).filter(|(_, n)| !n.is_empty()));
        }
    }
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
            sector: n(&info, "DeviceBlockSize"),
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
            } else {
                let id = s(&p, "DeviceIdentifier");
                let inside: Vec<String> = apfs.iter().filter(|(store, _)| *store == id).map(|(_, n)| n.clone()).collect();
                d.unnamed += usize::from(inside.is_empty());
                d.labels.extend(inside);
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
        n=$d.Number; path=$d.Path; model=$d.FriendlyName; size=$d.Size; sector=$d.LogicalSectorSize; bus=[string]$d.BusType; system=($d.IsSystem -or $d.IsBoot); \
        parts=@($p | ForEach-Object { [pscustomobject]@{id=[string]$_.PartitionNumber; size=$_.Size; letter=[string]$_.DriveLetter; \
        name=$(if (@('USB','SD','MMC') -contains [string]$d.BusType) { [string](Get-Volume -Partition $_ -ErrorAction SilentlyContinue).FileSystemLabel } else { '' })} }) } })";
    let raw = answer_of(crate::platform::powershell(SCRIPT), "PowerShell", ANSWER_WITHIN)?;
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
            sector: d["sector"].as_u64().unwrap_or(0),
            removable: may_be_offered(&bus, || identity::removable_media(d["path"].as_str().unwrap_or_default())),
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
            } else {
                disk.unnamed += 1;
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

#[cfg(test)]
mod offer_tests {
    use super::*;
    use crate::safety::{check, Policy, Refusal};

    #[test]
    fn a_soldered_chip_is_not_offered_as_a_card() {
        let judged = |bus: &str, says: Option<bool>| {
            let d = Disk { id: "PhysicalDrive1".into(), size: 64 << 30, serial: "1".into(), bus: bus.into(), removable: may_be_offered(bus, || says), ..Default::default() };
            check(&d, &Policy::default())
        };
        for bus in ["sd", "mmc"] {
            assert_eq!(judged(bus, Some(false)), Err(Refusal::Internal), "eMMC on {bus}");
            assert_eq!(judged(bus, None), Err(Refusal::Internal), "no answer on {bus}");
            assert_eq!(judged(bus, Some(true)), Ok(()), "a card in a built-in reader, {bus}");
        }
        // a USB drive is one whatever it says: many report a fixed medium
        for says in [Some(true), Some(false), None] {
            assert_eq!(judged("usb", says), Ok(()));
            for bus in ["nvme", "sata", "raid", "spaces", ""] {
                assert_eq!(judged(bus, says), Err(Refusal::Internal), "{bus}");
            }
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn a_tool_that_never_answers_is_given_up() {
        let t = Instant::now();
        let e = output_within("sleep", &["30"], Duration::from_millis(200)).unwrap_err();
        assert!(e.contains("does not answer") && t.elapsed() < Duration::from_secs(5), "{e}");
        // an answer larger than a pipe holds still comes through whole, and a failure keeps the tool's own words
        assert_eq!(output("head", &["-c", "3000000", "/dev/zero"]).unwrap().len(), 3_000_000);
        assert!(output("ls", &["/no such folder"]).unwrap_err().contains("ls failed: "));
        assert!(output("/no/such/tool", &[]).unwrap_err().contains("running /no/such/tool"));
    }
}
