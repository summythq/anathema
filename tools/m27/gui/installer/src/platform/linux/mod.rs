//! The real PC: the boot image this installer is the only program of.

pub mod disks;
mod sensors;
pub mod net;
pub mod target;

use super::*;
use std::process::{Command, Stdio};

const CORE: &str = "/opt/anathema/anathema-core";
const ASSETS: &str = "/opt/anathema/assets";

/// Broadcom's driver archives the b43 firmware is cut from, pinned by SHA-256. The firmware itself is never
/// shipped: it is fetched and extracted here, on the user's PC, the way Debian's firmware-b43-installer does it.
const B43: (&str, &[&str], &str, &str) = (
    "broadcom-wl-5.100.138.tar.bz2",
    // plain HTTP on purpose: the image has no TLS client of its own, and the file is accepted only by its digest
    &["http://mirror2.openwrt.org/sources/broadcom-wl-5.100.138.tar.bz2", "http://sources.openwrt.org/broadcom-wl-5.100.138.tar.bz2"],
    "f1e7067aac5b62b67b8b6e4c517990277804339ac16065eb13c731ff909ae46f",
    "broadcom-wl-5.100.138/linux/wl_apsta.o",
);
const B43_LEGACY: (&str, &[&str], &str, &str) = ("wl_apsta-3.130.20.0.o", &["http://mirror2.openwrt.org/sources/wl_apsta-3.130.20.0.o", "http://sources.openwrt.org/wl_apsta-3.130.20.0.o"], "7dba610b1d96dd14e901bcbce14cd6ecd1b1ac6f5c0035b0d6b6dc46a7c3ef90", "wl_apsta-3.130.20.0.o");

pub struct Linux {
    net: net::Net,
    /// Wi-Fi chips to pretend are there (`anathema.fake_pci=14e4:4315`): for testing the messages without the card
    fake_pci: Vec<(u16, u16)>,
    /// the cards whose Wake-on-LAN answer was logged already
    wake_told: std::sync::Mutex<std::collections::HashSet<String>>,
    notes: std::sync::Mutex<Vec<String>>,
}

/// The value of `name=` on the kernel command line.
pub fn cmdline(name: &str) -> Option<String> {
    let c = std::fs::read_to_string("/proc/cmdline").unwrap_or_default();
    c.split_whitespace().find_map(|a| a.strip_prefix(name).and_then(|r| r.strip_prefix('=').or(if r.is_empty() { Some("") } else { None })).map(str::to_string))
}

impl Linux {
    pub fn new() -> Linux {
        let _ = std::fs::create_dir_all("/run/anathema/tmp");
        let fake_pci = cmdline("anathema.fake_pci").map(|v| v.split(',').filter_map(|p| p.split_once(':').and_then(|(a, b)| Some((u16::from_str_radix(a, 16).ok()?, u16::from_str_radix(b, 16).ok()?)))).collect()).unwrap_or_default();
        Linux { net: net::Net::default(), fake_pci, wake_told: Default::default(), notes: Default::default() }
    }
}

impl Linux {
    /// Wake-on-LAN on one wired card, said once in the log for each card.
    fn arm_wake(&self, iface: &str) {
        if net::ifaces().iter().find(|i| i.name == iface).is_none_or(|i| i.kind != IfKind::Wired) {
            return;
        }
        let r = net::arm_wake_on_lan(iface);
        let mut told = self.wake_told.lock().unwrap();
        if told.insert(iface.to_string()) {
            let line = match r {
                Ok(true) => format!("{iface}: Wake-on-LAN is switched on (a magic packet starts this PC again after it is off)"),
                Ok(false) => format!("{iface}: this network card cannot do Wake-on-LAN"),
                Err(e) => format!("{iface}: {e}"),
            };
            self.notes.lock().unwrap().push(line);
        }
    }
}

impl Default for Linux {
    fn default() -> Self {
        Self::new()
    }
}

fn meminfo(key: &str) -> u64 {
    std::fs::read_to_string("/proc/meminfo").unwrap_or_default().lines().find_map(|l| l.strip_prefix(key)?.strip_prefix(':')?.split_whitespace().next()?.parse::<u64>().ok()).unwrap_or(0)
}

fn out(cmd: &str, args: &[&str]) -> String {
    Command::new(cmd).args(args).stdin(Stdio::null()).output().map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default()
}

impl Platform for Linux {
    fn name(&self) -> &'static str {
        "linux"
    }

    fn ifaces(&self) -> Vec<Iface> {
        net::ifaces()
    }
    fn link_up(&self, iface: &str) {
        net::link_up(iface);
        // armed as soon as the card is up, not only when the installer switches the PC off: a PC that switches
        // itself off (heat) never asks first
        self.arm_wake(iface);
    }
    fn phone(&self) -> bool {
        net::android_phone(Path::new("/sys/bus/usb/devices"))
    }
    fn dhcp(&self, iface: &str, wait: Duration) -> Result<Ipv4, String> {
        self.net.dhcp(iface, wait)
    }
    fn lease(&self, iface: &str) -> Option<Ipv4> {
        self.net.lease(iface)
    }
    fn apply_static(&self, iface: &str, ip: &Ipv4) -> Result<(), String> {
        self.net.apply_static(iface, ip)
    }
    fn release(&self, iface: &str) {
        self.net.release(iface)
    }
    fn wifi_gaps(&self) -> Vec<WifiGap> {
        net::wifi_gaps(&self.fake_pci)
    }
    fn wifi_scan(&self, iface: &str) -> Result<Vec<WifiNet>, String> {
        self.net.scan(iface)
    }
    fn wifi_join(&self, iface: &str, net: &WifiNet, password: &str) -> Result<(), JoinError> {
        self.net.join(iface, net, password)
    }
    fn fetch_b43_firmware(&self, legacy: bool, note: Note) -> Result<(), String> {
        let (name, urls, sha, member) = if legacy { B43_LEGACY } else { B43 };
        let dir = self.temp_dir().join("b43");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let file = dir.join(name);
        note("Downloading Broadcom's driver package");
        let mut got = false;
        // each source twice: the mirrors are slow and drop a connection now and then
        for url in urls.iter().flat_map(|u| [u, u]) {
            let ok = Command::new("wget").args(["-q", "-T", "60", "-O"]).arg(&file).arg(url).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status().map(|s| s.success()).unwrap_or(false);
            let digest = out("sha256sum", &[&file.display().to_string()]);
            if ok && digest.split_whitespace().next() == Some(sha) {
                got = true;
                break;
            }
            note("That copy was not the expected file; trying another source");
        }
        if !got {
            let _ = std::fs::remove_dir_all(&dir);
            return Err("the driver package could not be downloaded, or was not the expected file".into());
        }
        note("Extracting the firmware");
        let object = if name.ends_with(".tar.bz2") {
            if !Command::new("tar").args(["-xjf", name, member]).current_dir(&dir).status().map(|s| s.success()).unwrap_or(false) {
                return Err("the driver package could not be unpacked".into());
            }
            dir.join(member)
        } else {
            file.clone()
        };
        let _ = std::fs::create_dir_all("/lib/firmware");
        let cut = Command::new("b43-fwcutter").args(["-w", "/lib/firmware"]).arg(&object).stdin(Stdio::null()).output().map_err(|e| format!("b43-fwcutter: {e}"))?;
        let _ = std::fs::remove_dir_all(&dir);
        if !cut.status.success() {
            return Err(format!("the firmware could not be extracted: {}", String::from_utf8_lossy(&cut.stderr).lines().last().unwrap_or_default()));
        }
        note("Starting the Wi-Fi adapter");
        let module = if legacy { "b43legacy" } else { "b43" };
        let _ = Command::new("modprobe").args(["-r", module]).status();
        let _ = Command::new("modprobe").arg(module).status();
        // the interface takes a moment to appear
        for _ in 0..40 {
            if net::ifaces().iter().any(|i| i.kind == IfKind::Wifi) {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(250));
        }
        // with a pretended chip there is nothing to start: the firmware being in place is the result
        if !self.fake_pci.is_empty() {
            return Ok(());
        }
        Err("the firmware is in place, but the adapter did not start".into())
    }
    fn reach_apple(&self) -> Reach {
        net::reach_apple()
    }
    fn sync_clock(&self) -> bool {
        net::sync_clock()
    }

    fn disks(&self) -> Vec<Disk> {
        disks::list()
    }
    fn machine(&self) -> (u64, usize, Option<bool>) {
        let cpus = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(2);
        let mut battery = None;
        for e in std::fs::read_dir("/sys/class/power_supply").into_iter().flatten().flatten() {
            let rd = |f: &str| std::fs::read_to_string(e.path().join(f)).map(|s| s.trim().to_string()).unwrap_or_default();
            match rd("type").as_str() {
                "Battery" if rd("scope") != "Device" => battery = Some(battery.unwrap_or(false) || rd("status") == "Discharging"),
                "Mains" if rd("online") == "1" => battery = Some(false),
                _ => {}
            }
        }
        (meminfo("MemTotal") / 1024, cpus, battery)
    }
    fn mem_used_mib(&self) -> u64 {
        meminfo("MemTotal").saturating_sub(meminfo("MemAvailable")) / 1024
    }
    fn core(&self) -> CoreCmd {
        // the build area once there is one, RAM before that (the licence preview is small)
        let tmp = if Path::new(target::WORK).join("tmp").is_dir() { format!("{}/tmp", target::WORK) } else { "/run/anathema/tmp".to_string() };
        // A test image carries runtime objects built on Linux, without the manifest the core insists on. The image
        // build marks that in /etc/anathema/dev-rt, and only then is the core's check relaxed (it still warns).
        // A release image has the pinned objects and no marker.
        let build_flags = if Path::new("/etc/anathema/dev-rt").exists() { vec!["--allow-dev-rt".to_string()] } else { Vec::new() };
        CoreCmd { program: CORE.into(), assets: Some(ASSETS.into()), env: vec![("TMPDIR".into(), tmp), ("HOME".into(), "/root".into())], build_flags }
    }
    fn translator(&self) -> Translator {
        let tool = format!("{ASSETS}/m27aot");
        let available: Vec<String> = out(&tool, &["--backends"]).lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect();
        let clang = ["/usr/bin/clang", "/opt/anathema/assets/clang/bin/clang"].into_iter().find(|p| Path::new(p).exists()).map(str::to_string);
        let problem = if !Path::new(&tool).exists() {
            Some("the translator (m27aot) is not in this image".to_string())
        } else if !available.iter().any(|b| b == "cranelift") {
            Some(format!("its translator has no Cranelift backend (it has: {})", available.join(", ")))
        } else {
            None
        };
        Translator { backend: "cranelift".into(), glue: if clang.is_some() { "clang".into() } else { "cranelift".into() }, available, clang, confirmed: false, problem }
    }
    fn notes(&self) -> Vec<String> {
        std::mem::take(&mut *self.notes.lock().unwrap())
    }
    fn media(&self) -> Media {
        let Some(m) = anathema_mediapack::Manifest::embedded() else { return Media::Nowhere };
        // written by /etc/anathema/rc for a start from a USB drive; a netboot has no such file
        let boot = std::fs::read_to_string("/run/anathema/boot-disk").unwrap_or_default().trim().to_string();
        // The drive this PC was started from first, then every other one: with two sticks of one release plugged
        // in, the start-up script cannot tell which one the PC was started from — both carry the same label and
        // the same image — and names the first it finds, which need not be the one that carries the copy. Whatever
        // drive it is on, every block of the copy is checked against the list built into this program, so it is
        // either the copy this installer reads or nothing. A drive that cannot be read at all (a card reader with
        // no card in it) is passed over; one that carries a copy this installer cannot use is said so in the log.
        let mut names = disks::names();
        if !boot.is_empty() {
            if let Some(at) = names.iter().position(|n| *n == boot) {
                names.remove(at);
                names.insert(0, boot);
            }
        }
        let mut unusable = None;
        for name in names {
            let drive = Path::new("/dev").join(name);
            match look_for_pack(&drive, m.clone()) {
                PackLook::There => return Media::On(drive),
                PackLook::Unusable(why) => unusable = unusable.or(Some(why)),
                PackLook::NotHere => {}
            }
        }
        match unusable {
            Some(why) => Media::Unusable(why),
            None => Media::Nowhere,
        }
    }
    fn wifi_pack(&self) -> WifiPack {
        let mounted = std::fs::read_to_string("/proc/mounts").unwrap_or_default().lines().any(|l| l.split(' ').nth(1) == Some("/run/anathema/fw"));
        match (mounted, cmdline("anathema.boot").as_deref()) {
            (true, _) => WifiPack::Present,
            (false, Some("net")) => WifiPack::NotCarried,
            (false, _) => WifiPack::Missing,
        }
    }
    fn sensors(&self) -> crate::cooling::Sensors {
        let test = cmdline("anathema.test_temp").map(|_| Path::new("/run/anathema/test-temp"));
        sensors::read(test)
    }
    fn set_speed(&self, percent: u8) -> bool {
        sensors::set_speed(percent)
    }
    fn jobs_limit(&self) -> Option<usize> {
        cmdline("anathema.jobs").and_then(|v| v.parse::<usize>().ok()).filter(|n| *n >= 1)
    }
    fn log_dir(&self, _target: &Target) -> Option<PathBuf> {
        let dir = Path::new(target::ESP_MNT).join(target::LOG_DIR);
        (std::fs::create_dir_all(&dir).is_ok() && target::esp_mounted()).then_some(dir)
    }
    fn previous_log(&self) -> Option<String> {
        target::previous_log()
    }
    fn volume_target(&self, target: &Target) -> Result<Option<PathBuf>, String> {
        target::volume_target(target).map(Some)
    }
    fn versions(&self) -> Versions {
        // written by the image build from the bundle's own metadata and the checkout it was built from
        let v: serde_json::Value = std::fs::read_to_string("/etc/anathema/versions.json").ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        let get = |k: &str| v.get(k).and_then(|x| x.as_str()).unwrap_or("not recorded").to_string();
        Versions { release: get("release"), bundle: get("bundle"), engine_commit: get("engine_commit"), engine_contains: get("engine_contains"), image_id: std::fs::read_to_string("/etc/anathema/image-id").unwrap_or_default().trim().to_string(), safe_mode: cmdline("anathema.safe").is_some(), ..Versions::of_this_program() }
    }
    fn temp_dir(&self) -> PathBuf {
        "/run/anathema/tmp".into()
    }

    fn prepare_target(&self, disk: &Disk, layout: Layout, place: &Place, note: Note) -> Result<Target, DriveError> {
        target::prepare(disk, layout, place, note)
    }
    fn erase_unfinished(&self, disk: &Disk, note: Note) -> Result<(), DriveError> {
        target::erase_unfinished(disk, note)
    }
    fn save_running_log(&self, text: &str) -> Result<(), String> {
        target::save_running_log(text)
    }
    fn save_log(&self, reason: &str, text: &str) -> Result<String, String> {
        target::save_log(reason, text)
    }
    fn scratch_used(&self, _target: &Target) -> u64 {
        target::scratch_used()
    }
    fn write_system(&self, target: &Target, out: &Path, progress: &(dyn Fn(u64, u64) + Sync), note: Note) -> Result<(), String> {
        target::write_system(target, out, progress, note)
    }
    fn finish_target(&self, target: &Target, ok: bool, note: Note) -> Result<(), String> {
        target::finish(target, ok, note)
    }
    fn boot_entry(&self) -> Option<BootEntry> {
        target::last_boot_entry()
    }
    fn other_time_zone(&self, disks: &[Disk]) -> Option<String> {
        target::other_time_zone(disks)
    }
    fn other_system(&self, disk: &Disk, place: &Place) -> OtherSystem {
        target::other_system(disk, place)
    }
    fn vendor(&self) -> String {
        ["sys_vendor", "board_vendor"].iter().filter_map(|f| std::fs::read_to_string(format!("/sys/class/dmi/id/{f}")).ok()).map(|v| v.trim().to_string()).find(|v| !v.is_empty() && crate::model::boot_menu_key(v).is_some()).unwrap_or_default()
    }
    fn pick_other(&self, index: Option<usize>) {
        target::pick_other(index)
    }
    fn choose_start(&self, start: Start) {
        target::choose_start(start)
    }
    fn outcome(&self) -> Option<Outcome> {
        target::last_outcome()
    }
    fn start_macos_once(&self, disk: &Disk, note: Note) -> Result<(), String> {
        target::start_macos_once(disk, note)
    }
    fn boot_move_plan(&self, disk: &Disk) -> Result<BootMovePlan, String> {
        target::boot_move_plan(disk)
    }
    fn boot_move(&self, disk: &Disk, start: Option<Start>, note: Note) -> Result<String, String> {
        target::boot_move(disk, start, note)
    }

    fn power(&self, off: bool) {
        for i in self.ifaces().iter().filter(|i| i.kind == IfKind::Wired) {
            self.arm_wake(&i.name);
        }
        self.net.shutdown();
        unsafe { libc::sync() };
        // init runs the shutdown script (unmounts what is ours) and then does it
        let _ = Command::new(if off { "poweroff" } else { "reboot" }).status();
    }
    fn kernel_log(&self, after: u64) -> (Vec<String>, u64) {
        use std::io::Read;
        use std::os::unix::fs::OpenOptionsExt;
        let Ok(mut f) = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NONBLOCK).open("/dev/kmsg") else { return (vec![], after) };
        let (mut lines, mut next) = (vec![], after);
        let mut buf = [0u8; 8192];
        // one record per read: "priority,sequence,microseconds,flags;text"
        while let Ok(n) = f.read(&mut buf) {
            if n == 0 {
                break;
            }
            let rec = String::from_utf8_lossy(&buf[..n]);
            let Some((head, text)) = rec.split_once(';') else { continue };
            let mut h = head.split(',');
            let (_, seq, usec) = (h.next(), h.next().and_then(|s| s.parse::<u64>().ok()).unwrap_or(0), h.next().and_then(|s| s.parse::<u64>().ok()).unwrap_or(0));
            if seq < after {
                continue;
            }
            next = seq + 1;
            lines.push(format!("[{:5}.{:06}] {}", usec / 1_000_000, usec % 1_000_000, text.lines().next().unwrap_or_default()));
        }
        (lines, next)
    }
    fn resize_bar_on(&self) -> bool {
        sensors::resize_bar_on(std::path::Path::new("/sys/bus/pci/devices"))
    }
    fn laptop(&self) -> bool {
        std::fs::read_to_string("/sys/class/dmi/id/chassis_type").is_ok_and(|t| sensors::laptop_chassis(&t))
    }
    fn cpu_id(&self) -> Option<(u32, u32)> {
        let info = std::fs::read_to_string("/proc/cpuinfo").unwrap_or_default();
        let field = |key: &str| info.lines().find_map(|l| l.strip_prefix(key)?.trim_start().strip_prefix(':')?.trim().parse::<u32>().ok());
        Some((field("cpu family")?, field("model")?))
    }
    fn report(&self) -> serde_json::Value {
        let (ram, cpus, battery) = self.machine();
        serde_json::json!({
            "platform": "linux",
            "kernel": out("uname", &["-r"]).trim(),
            "image": std::fs::read_to_string("/etc/anathema/image-id").unwrap_or_default().trim(),
            "cmdline": std::fs::read_to_string("/proc/cmdline").unwrap_or_default().trim(),
            "uptime_seconds": std::fs::read_to_string("/proc/uptime").unwrap_or_default().split(' ').next().and_then(|s| s.parse::<f64>().ok()),
            "memory": {"total_mib": ram, "used_mib": self.mem_used_mib()},
            "cpus": cpus,
            "load": std::fs::read_to_string("/proc/loadavg").unwrap_or_default().trim(),
            "on_battery": battery,
            "interfaces": self.ifaces(),
            "addresses": out("ip", &["-o", "addr"]).lines().map(str::to_string).collect::<Vec<_>>(),
            "routes": out("ip", &["route"]).lines().map(str::to_string).collect::<Vec<_>>(),
            "resolv": std::fs::read_to_string("/etc/resolv.conf").unwrap_or_default(),
            "disks": self.disks(),
            "mounts": std::fs::read_to_string("/proc/mounts").unwrap_or_default().lines().filter(|l| l.starts_with("/dev/")).map(str::to_string).collect::<Vec<_>>(),
            "modules": std::fs::read_to_string("/proc/modules").unwrap_or_default().lines().count(),
            "boot_log": std::fs::read_to_string("/run/anathema/boot.log").unwrap_or_default().lines().map(str::to_string).collect::<Vec<_>>(),
            "sensors": self.sensors(),
            "thermal_zones": sensors::zones(),
        })
    }
}
