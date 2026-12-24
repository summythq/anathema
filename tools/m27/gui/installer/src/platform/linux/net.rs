//! The network of the boot image: interfaces from sysfs, addresses through busybox `udhcpc` and `ip`, Wi-Fi
//! through wpa_supplicant's control socket. No NetworkManager, no D-Bus.

use crate::model::*;
use crate::platform::JoinError;
use std::collections::HashMap;
use std::fs;
use std::net::{TcpStream, ToSocketAddrs};
use std::os::unix::net::UnixDatagram;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

fn rd(p: impl AsRef<Path>) -> String {
    fs::read_to_string(p).map(|s| s.trim().to_string()).unwrap_or_default()
}

fn sh(cmd: &str, args: &[&str]) -> Result<String, String> {
    let o = Command::new(cmd).args(args).stdin(Stdio::null()).output().map_err(|e| format!("{cmd}: {e}"))?;
    if o.status.success() {
        Ok(String::from_utf8_lossy(&o.stdout).into_owned())
    } else {
        Err(format!("{cmd} {}: {}", args.join(" "), String::from_utf8_lossy(&o.stderr).trim()))
    }
}

pub fn driver_of(iface: &str) -> String {
    fs::read_link(format!("/sys/class/net/{iface}/device/driver")).ok().and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned())).unwrap_or_default()
}

pub fn ifaces() -> Vec<Iface> {
    let mut v: Vec<Iface> = fs::read_dir("/sys/class/net").map(|d| d.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect::<Vec<_>>()).unwrap_or_default().into_iter().filter(|n| {
        // real hardware only: it has a device behind it (loopback, tunnels and bridges do not)
        n != "lo" && Path::new(&format!("/sys/class/net/{n}/device")).exists() && rd(format!("/sys/class/net/{n}/type")) == "1"
    }).map(|name| {
        let base = format!("/sys/class/net/{name}");
        let driver = driver_of(&name);
        let kind = if Path::new(&format!("{base}/wireless")).exists() || Path::new(&format!("{base}/phy80211")).exists() {
            IfKind::Wifi
        } else if matches!(driver.as_str(), "rndis_host" | "ipheth" | "cdc_ncm" | "cdc_ether" | "cdc_mbim") {
            // a phone sharing its connection over USB looks like a network card of one of these kinds
            IfKind::Tether
        } else {
            IfKind::Wired
        };
        // `carrier` cannot be read while the interface is down
        let up = u32::from_str_radix(rd(format!("{base}/flags")).trim_start_matches("0x"), 16).unwrap_or(0) & libc::IFF_UP as u32 != 0;
        Iface { carrier: rd(format!("{base}/carrier")) == "1", up, index: rd(format!("{base}/ifindex")).parse().unwrap_or(0), name, kind, driver }
    }).collect();
    v.sort_by(|a, b| (a.kind as u8, &a.name).cmp(&(b.kind as u8, &b.name)));
    v
}

/// An Android phone among the devices in `usb` (/sys/bus/usb/devices): it offers its files (MTP) or its debugging port
/// whether or not it shares its connection. (A camera offers pictures only, PTP, and is not taken for one.)
pub fn android_phone(usb: &Path) -> bool {
    fs::read_dir(usb).into_iter().flatten().flatten().any(|e| {
        let name = e.file_name().to_string_lossy().into_owned();
        let Some((device, _)) = name.split_once(':') else { return false };
        let class = ["bInterfaceClass", "bInterfaceSubClass", "bInterfaceProtocol"].map(|f| rd(e.path().join(f)));
        let debugging = class == ["ff", "42", "01"];
        (debugging || rd(e.path().join("interface")) == "MTP") && rd(usb.join(device).join("idVendor")) != "05ac"
    })
}

pub fn link_up(iface: &str) {
    let _ = sh("ip", &["link", "set", iface, "up"]);
}

/// Asks a wired network card to wake the PC when it is sent a "magic packet" (Wake-on-LAN), where the card can.
/// A PC that the installer switched off, or that switched itself off, can then be started again from another
/// computer on the network: a lab does that, and so can a person whose PC sits under a desk. Ok(true): armed;
/// Ok(false): this card cannot.
pub fn arm_wake_on_lan(iface: &str) -> Result<bool, String> {
    // ethtool's ioctl: ETHTOOL_GWOL asks what the card supports, ETHTOOL_SWOL sets it
    #[repr(C)]
    #[derive(Default)]
    struct WolInfo {
        cmd: u32,
        supported: u32,
        wolopts: u32,
        sopass: [u8; 6],
    }
    #[repr(C)]
    struct IfReq {
        name: [u8; 16],
        data: *mut WolInfo,
        pad: [u8; 16],
    }
    const SIOCETHTOOL: libc::c_ulong = 0x8946;
    const ETHTOOL_GWOL: u32 = 5;
    const ETHTOOL_SWOL: u32 = 6;
    const WAKE_MAGIC: u32 = 1 << 5;
    if iface.len() > 15 {
        return Err("the interface's name is too long".into());
    }
    let fd = unsafe { libc::socket(libc::AF_INET, libc::SOCK_DGRAM | libc::SOCK_CLOEXEC, 0) };
    if fd < 0 {
        return Err("no socket".into());
    }
    let mut info = WolInfo { cmd: ETHTOOL_GWOL, ..Default::default() };
    let mut req = IfReq { name: [0; 16], data: &mut info, pad: [0; 16] };
    req.name[..iface.len()].copy_from_slice(iface.as_bytes());
    let mut call = |info: &mut WolInfo| {
        req.data = info;
        unsafe { libc::ioctl(fd, SIOCETHTOOL as libc::Ioctl, &mut req) }
    };
    let result = if call(&mut info) != 0 {
        Err(format!("the card's driver does not answer about Wake-on-LAN ({})", std::io::Error::last_os_error()))
    } else if info.supported & WAKE_MAGIC == 0 {
        Ok(false)
    } else {
        let mut set = WolInfo { cmd: ETHTOOL_SWOL, wolopts: WAKE_MAGIC, ..Default::default() };
        if call(&mut set) != 0 { Err(format!("Wake-on-LAN could not be switched on ({})", std::io::Error::last_os_error())) } else { Ok(true) }
    };
    unsafe { libc::close(fd) };
    result
}

#[derive(Default)]
pub struct Net {
    /// the udhcpc that keeps each interface's lease alive
    dhcp: Mutex<HashMap<String, Child>>,
    wpa: Mutex<Option<Child>>,
}

fn prefix_of(mask: &str) -> Option<u32> {
    if let Ok(p) = mask.trim_start_matches('/').parse::<u32>() {
        return (p <= 32).then_some(p);
    }
    mask.parse::<std::net::Ipv4Addr>().ok().map(|m| u32::from(m).leading_ones())
}

fn write_resolv(dns: &str) {
    let lines: String = dns.split([' ', ',']).filter(|s| !s.is_empty()).map(|s| format!("nameserver {s}\n")).collect();
    let _ = fs::write("/etc/resolv.conf", lines);
}

fn lease_file(iface: &str) -> PathBuf {
    PathBuf::from(format!("/run/anathema/lease-{iface}"))
}

/// The lease as the udhcpc script writes it down.
fn parse_lease(text: &str) -> Option<Ipv4> {
    let f: HashMap<&str, &str> = text.lines().filter_map(|l| l.split_once('=')).collect();
    let get = |k: &str| f.get(k).copied().unwrap_or_default();
    let ip = Ipv4 { address: get("ip").to_string(), mask: get("mask").to_string(), gateway: get("router").split(' ').next().unwrap_or_default().to_string(), dns: get("dns").to_string() };
    (!ip.address.is_empty()).then_some(ip)
}

impl Net {
    fn stop_dhcp(&self, iface: &str) {
        if let Some(mut c) = self.dhcp.lock().unwrap().remove(iface) {
            let _ = c.kill();
            let _ = c.wait();
        }
    }

    pub fn dhcp(&self, iface: &str, wait: Duration) -> Result<Ipv4, String> {
        self.stop_dhcp(iface);
        let lease = lease_file(iface);
        let _ = fs::remove_file(&lease);
        // stays in the foreground as our child and renews the lease for as long as the installation takes
        let child = Command::new("udhcpc")
            .args(["-i", iface, "-f", "-t", "8", "-T", "2", "-A", "5", "-s", "/usr/share/udhcpc/anathema.script"])
            .env("ANATHEMA_LEASE", &lease)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("udhcpc: {e}"))?;
        self.dhcp.lock().unwrap().insert(iface.to_string(), child);
        let t = Instant::now();
        while t.elapsed() < wait {
            if let Some(ip) = self.lease(iface) {
                return Ok(ip);
            }
            std::thread::sleep(Duration::from_millis(150));
        }
        // udhcpc stays and asks again every few seconds: a router that has just been restarted answers later
        Err("no answer from a DHCP server yet".into())
    }

    /// What the running udhcpc of this interface was given, if anything yet.
    pub fn lease(&self, iface: &str) -> Option<Ipv4> {
        if !self.dhcp.lock().unwrap().contains_key(iface) {
            return None;
        }
        parse_lease(&fs::read_to_string(lease_file(iface)).ok()?)
    }

    pub fn apply_static(&self, iface: &str, ip: &Ipv4) -> Result<(), String> {
        self.stop_dhcp(iface);
        let prefix = prefix_of(&ip.mask).ok_or("the subnet mask is not valid")?;
        sh("ip", &["link", "set", iface, "up"])?;
        sh("ip", &["addr", "flush", "dev", iface])?;
        sh("ip", &["addr", "add", &format!("{}/{prefix}", ip.address), "dev", iface])?;
        sh("ip", &["route", "replace", "default", "via", &ip.gateway, "dev", iface]).map_err(|_| format!("the router {} is not in the network of {}", ip.gateway, ip.address))?;
        write_resolv(if ip.dns.is_empty() { &ip.gateway } else { &ip.dns });
        Ok(())
    }

    pub fn release(&self, iface: &str) {
        self.stop_dhcp(iface);
        let _ = sh("ip", &["addr", "flush", "dev", iface]);
    }

    // ---- Wi-Fi: wpa_supplicant over its control socket ---------------------------------------------------------

    fn supplicant(&self, iface: &str) -> Result<Ctrl, String> {
        let sock = PathBuf::from(format!("/run/wpa_supplicant/{iface}"));
        let mut w = self.wpa.lock().unwrap();
        let alive = w.as_mut().is_some_and(|c| c.try_wait().ok().flatten().is_none());
        if !alive || !sock.exists() {
            if let Some(mut c) = w.take() {
                let _ = c.kill();
                let _ = c.wait();
            }
            let _ = fs::create_dir_all("/run/wpa_supplicant");
            let _ = fs::remove_file(&sock);
            fs::write("/run/anathema/wpa.conf", "ctrl_interface=/run/wpa_supplicant\nupdate_config=0\nap_scan=1\n").map_err(|e| e.to_string())?;
            link_up(iface);
            let c = Command::new("wpa_supplicant").args(["-i", iface, "-D", "nl80211,wext", "-c", "/run/anathema/wpa.conf"]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().map_err(|e| format!("wpa_supplicant: {e}"))?;
            *w = Some(c);
            let t = Instant::now();
            while !sock.exists() {
                if t.elapsed() > Duration::from_secs(8) {
                    return Err("the Wi-Fi adapter did not start".into());
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        }
        Ctrl::open(&sock)
    }

    pub fn scan(&self, iface: &str) -> Result<Vec<WifiNet>, String> {
        let c = self.supplicant(iface)?;
        c.attach()?;
        let r = c.ask("SCAN")?;
        if !r.starts_with("OK") && !r.contains("BUSY") {
            return Err(format!("the adapter refused to scan ({})", r.trim()));
        }
        c.wait_event(Duration::from_secs(12), |e| e.contains("CTRL-EVENT-SCAN-RESULTS") || e.contains("CTRL-EVENT-SCAN-FAILED"));
        Ok(parse_scan(&c.ask("SCAN_RESULTS")?))
    }

    /// Joins a network. The password goes to wpa_supplicant and nowhere else: no command with it is logged.
    pub fn join(&self, iface: &str, net: &WifiNet, password: &str) -> Result<(), JoinError> {
        let other = |e: String| JoinError::Other(e);
        let c = self.supplicant(iface).map_err(other)?;
        c.attach().map_err(other)?;
        let _ = c.ask("REMOVE_NETWORK all");
        let id = c.ask("ADD_NETWORK").map_err(other)?.trim().to_string();
        let set = |k: &str, v: &str| -> Result<(), JoinError> {
            let r = c.ask(&format!("SET_NETWORK {id} {k} {v}")).map_err(JoinError::Other)?;
            if r.starts_with("OK") { Ok(()) } else { Err(JoinError::Other(format!("the adapter refused the setting {k}"))) }
        };
        // the name as hex, so any bytes a network calls itself by go through
        set("ssid", &net.ssid.bytes().map(|b| format!("{b:02x}")).collect::<String>())?;
        set("scan_ssid", "1")?;
        let quoted = format!("\"{password}\"");
        match net.security {
            WifiSecurity::Open => set("key_mgmt", "NONE")?,
            WifiSecurity::Wep => {
                set("key_mgmt", "NONE")?;
                // 5 or 13 characters as they are, 10 or 26 hex digits as a key
                let hex = matches!(password.len(), 10 | 26) && password.chars().all(|c| c.is_ascii_hexdigit());
                set("wep_key0", if hex { password } else { &quoted })?;
                set("wep_tx_keyidx", "0")?;
            }
            WifiSecurity::Psk => {
                set("key_mgmt", "WPA-PSK WPA-PSK-SHA256")?;
                let raw = password.len() == 64 && password.chars().all(|c| c.is_ascii_hexdigit());
                set("psk", if raw { password } else { &quoted })?;
            }
            WifiSecurity::Sae => {
                // WPA3, and WPA2 as well where the network offers both
                set("key_mgmt", "SAE WPA-PSK")?;
                set("ieee80211w", "1")?;
                set("sae_password", &quoted)?;
                if (8..=63).contains(&password.len()) {
                    set("psk", &quoted)?;
                }
            }
            WifiSecurity::Enterprise => return Err(JoinError::Other("this network asks for a user name and a certificate".into())),
        }
        c.ask(&format!("SELECT_NETWORK {id}")).map_err(other)?;
        let mut not_found = 0;
        let mut verdict = None;
        c.wait_event(Duration::from_secs(30), |e| {
            if e.contains("CTRL-EVENT-CONNECTED") {
                verdict = Some(Ok(()));
            } else if e.contains("WRONG_KEY") || e.contains("pre-shared key may be incorrect") || e.contains("CTRL-EVENT-AUTH-REJECT") {
                verdict = Some(Err(JoinError::WrongPassword));
            } else if e.contains("CTRL-EVENT-NETWORK-NOT-FOUND") {
                not_found += 1;
                if not_found >= 3 {
                    verdict = Some(Err(JoinError::NotFound));
                }
            }
            verdict.is_some()
        });
        let r = verdict.unwrap_or(Err(JoinError::Timeout));
        if r.is_err() {
            let _ = c.ask(&format!("REMOVE_NETWORK {id}"));
        }
        r
    }

    pub fn shutdown(&self) {
        for (_, mut c) in self.dhcp.lock().unwrap().drain() {
            let _ = c.kill();
            let _ = c.wait();
        }
        if let Some(mut c) = self.wpa.lock().unwrap().take() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

/// wpa_supplicant's control interface: a datagram socket of our own, connected to the one it serves.
struct Ctrl {
    sock: UnixDatagram,
    own: PathBuf,
}

impl Ctrl {
    fn open(server: &Path) -> Result<Ctrl, String> {
        static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let own = PathBuf::from(format!("/run/anathema/wpa-ctrl-{}-{}", std::process::id(), N.fetch_add(1, std::sync::atomic::Ordering::SeqCst)));
        let _ = fs::remove_file(&own);
        let sock = UnixDatagram::bind(&own).map_err(|e| format!("the Wi-Fi control socket: {e}"))?;
        sock.connect(server).map_err(|e| format!("the Wi-Fi control socket: {e}"))?;
        Ok(Ctrl { sock, own })
    }
    /// Sends a command and returns its answer; events that arrive in between are skipped.
    fn ask(&self, cmd: &str) -> Result<String, String> {
        self.sock.send(cmd.as_bytes()).map_err(|e| e.to_string())?;
        let _ = self.sock.set_read_timeout(Some(Duration::from_secs(10)));
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            let n = self.sock.recv(&mut buf).map_err(|e| format!("the Wi-Fi adapter did not answer: {e}"))?;
            if !buf[..n].starts_with(b"<") {
                return Ok(String::from_utf8_lossy(&buf[..n]).into_owned());
            }
        }
    }
    fn attach(&self) -> Result<(), String> {
        self.ask("ATTACH").map(|_| ())
    }
    /// Reads events until `stop` says so or the time is up.
    fn wait_event(&self, limit: Duration, mut stop: impl FnMut(&str) -> bool) {
        let t = Instant::now();
        let mut buf = vec![0u8; 8192];
        while let Some(left) = limit.checked_sub(t.elapsed()) {
            let _ = self.sock.set_read_timeout(Some(left.max(Duration::from_millis(50))));
            match self.sock.recv(&mut buf) {
                Ok(n) => {
                    if stop(&String::from_utf8_lossy(&buf[..n])) {
                        return;
                    }
                }
                Err(_) => return,
            }
        }
    }
}

impl Drop for Ctrl {
    fn drop(&mut self) {
        let _ = self.sock.send(b"DETACH");
        let _ = fs::remove_file(&self.own);
    }
}

/// wpa_supplicant prints a name's bytes that are not plain ASCII as \xNN and a few escapes.
fn unescape(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = vec![];
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'\\' && i + 1 < b.len() {
            match b[i + 1] {
                b'x' if i + 3 < b.len() => {
                    if let Ok(v) = u8::from_str_radix(&s[i + 2..i + 4], 16) {
                        out.push(v);
                        i += 4;
                        continue;
                    }
                }
                b'\\' => {
                    out.push(b'\\');
                    i += 2;
                    continue;
                }
                b'"' => {
                    out.push(b'"');
                    i += 2;
                    continue;
                }
                b'n' => {
                    out.push(b'\n');
                    i += 2;
                    continue;
                }
                b't' => {
                    out.push(b'\t');
                    i += 2;
                    continue;
                }
                _ => {}
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// "bssid / frequency / signal level / flags / ssid", tab separated, one network a line.
pub fn parse_scan(text: &str) -> Vec<WifiNet> {
    text.lines().skip(1).filter_map(|l| {
        let f: Vec<&str> = l.splitn(5, '\t').collect();
        let (dbm, flags, ssid) = (f.get(2)?.parse::<i32>().ok()?, *f.get(3)?, unescape(f.get(4)?));
        if ssid.is_empty() || ssid.chars().all(|c| c == '\0') {
            return None; // a network that hides its name
        }
        let security = if flags.contains("EAP") {
            WifiSecurity::Enterprise
        } else if flags.contains("SAE") {
            WifiSecurity::Sae
        } else if flags.contains("PSK") {
            WifiSecurity::Psk
        } else if flags.contains("WEP") {
            WifiSecurity::Wep
        } else {
            WifiSecurity::Open
        };
        // -90 dBm is the edge of usable, -50 as good as it gets
        let signal = (((dbm + 90) as f32 / 40.0).clamp(0.0, 1.0) * 100.0) as u8;
        Some(WifiNet { ssid, signal, security })
    }).collect()
}

/// Can Apple's servers be reached? Names first, then a connection. (That the answer is really Apple's is proven
/// by the licence fetch, which checks certificates.)
pub fn reach_apple() -> Reach {
    // a clock from before this installer was made cannot verify anyone
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let clock_bad = now < 1_796_000_000;
    let mut dns_ok = false;
    for host in ["swscan.apple.com:443", "swcdn.apple.com:443"] {
        let (tx, rx) = std::sync::mpsc::channel();
        let h = host.to_string();
        std::thread::spawn(move || {
            let _ = tx.send(h.to_socket_addrs().map(|a| a.collect::<Vec<_>>()));
        });
        let Ok(Ok(addrs)) = rx.recv_timeout(Duration::from_secs(8)) else { continue };
        dns_ok |= !addrs.is_empty();
        if addrs.iter().take(3).any(|a| TcpStream::connect_timeout(a, Duration::from_secs(6)).is_ok()) {
            return if clock_bad { Reach::Clock } else { Reach::Ok };
        }
    }
    if dns_ok { Reach::Blocked } else { Reach::Dns }
}

/// Sets the clock from the network. True if it moved by more than a minute.
pub fn sync_clock() -> bool {
    let before = std::time::SystemTime::now();
    let mut c = match Command::new("ntpd").args(["-n", "-q", "-p", "time.apple.com", "-p", "pool.ntp.org"]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn() {
        Ok(c) => c,
        Err(_) => return false,
    };
    let t = Instant::now();
    loop {
        match c.try_wait() {
            Ok(Some(_)) => break,
            _ if t.elapsed() > Duration::from_secs(10) => {
                let _ = c.kill();
                let _ = c.wait();
                return false;
            }
            _ => std::thread::sleep(Duration::from_millis(100)),
        }
    }
    let after = std::time::SystemTime::now();
    let moved = after.duration_since(before).or_else(|e| Ok::<_, ()>(e.duration())).map(|d| d.as_secs()).unwrap_or(0);
    moved > 60 + t.elapsed().as_secs()
}

/// Broadcom Wi-Fi chips that are there but cannot work as shipped, and why.
pub fn wifi_gaps(fake: &[(u16, u16)]) -> Vec<WifiGap> {
    let mut found: Vec<(u16, u16, String, bool)> = fake.iter().map(|&(v, d)| (v, d, String::new(), false)).collect();
    for e in fs::read_dir("/sys/bus/pci/devices").into_iter().flatten().flatten() {
        let hex = |f: &str| u32::from_str_radix(rd(e.path().join(f)).trim_start_matches("0x"), 16).unwrap_or(0);
        if hex("class") >> 8 != 0x0280 {
            continue;
        }
        let driver = fs::read_link(e.path().join("driver")).ok().and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned())).unwrap_or_default();
        let has_iface = e.path().join("net").exists() || fs::read_dir(e.path()).into_iter().flatten().flatten().any(|s| s.path().join("net").exists());
        found.push((hex("vendor") as u16, hex("device") as u16, driver, has_iface));
    }
    let b43_fw = Path::new("/lib/firmware/b43").exists() || Path::new("/lib/firmware/b43legacy").exists();
    found.into_iter().filter(|(_, _, _, has_iface)| !has_iface).filter_map(|(v, d, driver, _)| {
        if v != 0x14e4 {
            // any other adapter with a driver but no interface: its firmware did not load
            return (!driver.is_empty()).then(|| WifiGap::MissingFirmware { chip: format!("{v:04x}:{d:04x}") });
        }
        let (name, class) = broadcom(d);
        let chip = format!("Broadcom {name}");
        match class {
            Bcm::WlOnly => Some(WifiGap::NoDriver { chip }),
            Bcm::B43 | Bcm::B43Legacy if !b43_fw => Some(WifiGap::NeedsB43Firmware { chip, legacy: class == Bcm::B43Legacy }),
            Bcm::Fullmac | Bcm::Softmac if !driver.is_empty() => Some(WifiGap::MissingFirmware { chip }),
            _ => None,
        }
    }).collect()
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Bcm {
    /// b43: the driver is in the image, its firmware must be cut from Broadcom's driver on the user's PC
    B43,
    B43Legacy,
    /// only Broadcom's closed `wl` driver
    WlOnly,
    /// brcmsmac, firmware in linux-firmware
    Softmac,
    /// brcmfmac, firmware in linux-firmware
    Fullmac,
}

/// Which driver serves a Broadcom 802.11 PCI id (from the id tables of b43, b43legacy, brcmsmac and brcmfmac, and
/// the list of chips only `wl` supports).
pub fn broadcom(device: u16) -> (&'static str, Bcm) {
    match device {
        0x4301 => ("BCM4301", Bcm::B43Legacy),
        0x4306 | 0x4320 | 0x4324 | 0x4325 => ("BCM4306", Bcm::B43Legacy),
        0x4307 => ("BCM4306", Bcm::B43),
        0x4311 | 0x4312 => ("BCM4311", Bcm::B43),
        0x4315 => ("BCM4312", Bcm::B43),
        0x4318 | 0x4319 => ("BCM4318", Bcm::B43),
        0x4321 | 0x4328 | 0x4329 | 0x432a => ("BCM4321", Bcm::B43),
        0x432b | 0x432c | 0x432d => ("BCM4322", Bcm::B43),
        0x4331 => ("BCM4331", Bcm::B43),
        0x4350 => ("BCM43222", Bcm::B43),
        0x4353 | 0x4357 => ("BCM43224", Bcm::Softmac),
        0x4727 => ("BCM4313", Bcm::Softmac),
        0x0576 => ("BCM43224", Bcm::Softmac),
        0x4358 => ("BCM43227", Bcm::WlOnly),
        0x4359 => ("BCM43228", Bcm::WlOnly),
        0x4365 => ("BCM43142", Bcm::WlOnly),
        0x43a0 | 0x43a1 | 0x43a2 => ("BCM4360", Bcm::WlOnly),
        0x43b1 => ("BCM4352", Bcm::WlOnly),
        0x43a3 | 0x43ec | 0x43ba | 0x43bb | 0x43bc | 0x43d3 | 0x43d9 | 0x43e9 | 0x4464 | 0x4415 | 0x4425 | 0x4433 => ("Wi-Fi", Bcm::Fullmac),
        _ => ("Wi-Fi", Bcm::Fullmac),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scan_results_become_networks() {
        let text = "bssid / frequency / signal level / flags / ssid\n\
            02:00:00:00:00:01\t2412\t-48\t[WPA2-PSK-CCMP][ESS]\tHome\n\
            02:00:00:00:00:02\t5180\t-71\t[WPA2-SAE-CCMP][ESS]\tM\\xc3\\xbcller WLAN\n\
            02:00:00:00:00:03\t2437\t-90\t[ESS]\tGuest\n\
            02:00:00:00:00:04\t2437\t-60\t[WPA2-EAP-CCMP][ESS]\teduroam\n\
            02:00:00:00:00:05\t2437\t-60\t[WEP][ESS]\told\n\
            02:00:00:00:00:06\t2437\t-60\t[WPA2-PSK-CCMP][ESS]\t\n";
        let n = parse_scan(text);
        assert_eq!(n.len(), 5, "a network without a name is left out");
        assert_eq!((n[0].ssid.as_str(), n[0].security, n[0].signal), ("Home", WifiSecurity::Psk, 100));
        assert_eq!((n[1].ssid.as_str(), n[1].security), ("Müller WLAN", WifiSecurity::Sae));
        assert_eq!((n[2].security, n[2].signal), (WifiSecurity::Open, 0));
        assert_eq!(n[3].security, WifiSecurity::Enterprise);
        assert_eq!(n[4].security, WifiSecurity::Wep);
    }

    #[test]
    fn a_lease_is_read_once_it_has_an_address() {
        let ip = parse_lease("ip=192.168.1.7\nmask=255.255.255.0\nrouter=192.168.1.1 192.168.1.2\ndns=1.1.1.1 9.9.9.9\nlease=3600\n").unwrap();
        assert_eq!((ip.address.as_str(), ip.gateway.as_str(), ip.dns.as_str()), ("192.168.1.7", "192.168.1.1", "1.1.1.1 9.9.9.9"));
        assert!(parse_lease("").is_none() && parse_lease("ip=\nmask=\n").is_none());
    }

    #[test]
    fn a_phone_is_told_from_other_usb_devices() {
        let dir = std::env::temp_dir().join(format!("anathema-usb-{}", std::process::id()));
        let device = |dev: &str, vendor: &str, class: [&str; 3], text: &str| {
            let i = dir.join(format!("{dev}:1.0"));
            fs::create_dir_all(&i).unwrap();
            fs::create_dir_all(dir.join(dev)).unwrap();
            fs::write(dir.join(dev).join("idVendor"), format!("{vendor}\n")).unwrap();
            for (f, v) in ["bInterfaceClass", "bInterfaceSubClass", "bInterfaceProtocol", "interface"].iter().zip([class[0], class[1], class[2], text]) {
                fs::write(i.join(f), format!("{v}\n")).unwrap();
            }
        };
        device("1-1", "046d", ["03", "01", "02"], "");
        device("1-2", "04a9", ["06", "01", "01"], "");
        device("1-3", "05ac", ["06", "01", "01"], "PTP");
        assert!(!android_phone(&dir), "a mouse, a camera and an iPhone");
        device("1-4", "18d1", ["06", "01", "01"], "MTP");
        assert!(android_phone(&dir));
        let _ = fs::remove_dir_all(&dir);
        assert!(!android_phone(&dir));
    }

    #[test]
    fn masks() {
        assert_eq!(prefix_of("255.255.255.0"), Some(24));
        assert_eq!(prefix_of("255.255.252.0"), Some(22));
        assert_eq!(prefix_of("/16"), Some(16));
        assert_eq!(prefix_of("24"), Some(24));
        assert_eq!(prefix_of("nonsense"), None);
    }

    #[test]
    fn broadcom_chips_are_sorted_into_their_drivers() {
        assert_eq!(broadcom(0x4315), ("BCM4312", Bcm::B43));
        assert_eq!(broadcom(0x4320).1, Bcm::B43Legacy);
        assert_eq!(broadcom(0x43a0), ("BCM4360", Bcm::WlOnly));
        assert_eq!(broadcom(0x43b1), ("BCM4352", Bcm::WlOnly));
        assert_eq!(broadcom(0x4727).1, Bcm::Softmac);
        // a simulated chip with no driver and no firmware: the two messages the wizard has
        let gaps = wifi_gaps(&[(0x14e4, 0x4315), (0x14e4, 0x43a0)]);
        if !Path::new("/lib/firmware/b43").exists() {
            assert!(gaps.contains(&WifiGap::NeedsB43Firmware { chip: "Broadcom BCM4312".into(), legacy: false }));
        }
        assert!(gaps.contains(&WifiGap::NoDriver { chip: "Broadcom BCM4360".into() }));
    }
}
