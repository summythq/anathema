use crate::{
    app_data, emit,
    image::{self, Layout, SECTOR},
    powershell,
};
use anyhow::{bail, ensure, Context, Result};
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_FLAG_WRITE_THROUGH, FILE_SHARE_READ, FILE_SHARE_WRITE, SECURITY_IDENTIFICATION,
    SECURITY_SQOS_PRESENT,
};
use windows_sys::Win32::System::Ioctl::{
    FSCTL_DISMOUNT_VOLUME, FSCTL_LOCK_VOLUME, IOCTL_DISK_GET_LENGTH_INFO,
    IOCTL_DISK_UPDATE_PROPERTIES, IOCTL_STORAGE_GET_DEVICE_NUMBER,
};
use windows_sys::Win32::System::IO::DeviceIoControl;

const MIN_BYTES: u64 = 30_500_000_000;

/// Test-only: allow file-backed .vhd/.vhdx disks. Off unless ANATHEMA_TEST_VIRTUAL_DISK=1.
fn test_virtual_enabled() -> bool {
    std::env::var("ANATHEMA_TEST_VIRTUAL_DISK").is_ok_and(|v| v == "1")
}

#[derive(Deserialize, Clone)]
struct Disk {
    number: u32,
    model: String,
    size: u64,
    sector: u64,
    removable: bool,
    system: bool,
    unavailable: bool,
    identity: String,
    layout: String,
    volumes: Vec<String>,
    paths: Vec<String>,
    #[serde(default, rename = "virtualTest")]
    virtual_test: bool,
    /// The storage bus as Windows names it (`USB`, `SATA`, `NVMe`...). Missing means USB.
    #[serde(default)]
    bus: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    number: u32,
    fingerprint: String,
    typed: String,
    backup: bool,
    size: u64,
    digest: String,
    /// Set only when the person turned on "Show internal drives (advanced)". Never lets a system disk through.
    #[serde(default)]
    allow_fixed: bool,
}

impl Disk {
    fn label(&self) -> String {
        if self.model.is_empty() {
            format!("disk{}", self.number)
        } else {
            self.model.clone()
        }
    }

    fn fingerprint(&self) -> String {
        let bytes = json!([
            self.number,
            self.identity,
            self.layout,
            self.size,
            self.sector,
            self.model,
            self.volumes
        ]);
        format!("{:x}", Sha256::digest(bytes.to_string()))
    }

    fn bus(&self) -> &str {
        if self.bus.is_empty() {
            "USB"
        } else {
            &self.bus
        }
    }

    /// The reasons are the texts of DESIGN.md 7.3. `allow_fixed` lifts only the removable rule: the disk Windows runs
    /// from is never allowed.
    fn blocked(&self, bytes: u64, allow_fixed: bool) -> Option<&'static str> {
        if self.system {
            Some("This disk contains Windows.")
        } else if !self.removable
            && !allow_fixed
            && !(self.virtual_test && test_virtual_enabled())
        {
            Some("This isn’t a removable USB drive.")
        } else if self.unavailable {
            Some("Windows can’t write to this drive right now. It may be read-only or still starting up.")
        } else if self.identity.trim().is_empty() {
            Some("Windows can’t identify this drive reliably.")
        } else if self.sector != SECTOR || !self.size.is_multiple_of(SECTOR) {
            Some("This drive uses a sector size the installer can’t write.")
        } else if self.size < MIN_BYTES {
            Some("Use a drive of 32 GB or larger.")
        } else if self.size < bytes {
            Some("The installer is larger than this drive.")
        } else {
            None
        }
    }

    fn authorize(&self, r: &Request) -> Result<()> {
        ensure!(
            r.backup && r.typed == self.label(),
            "Confirm the exact drive name and your backup first"
        );
        ensure!(
            self.number == r.number && self.fingerprint() == r.fingerprint,
            "The USB drive changed. Rescan and select it again."
        );
        if let Some(reason) = self.blocked(r.size, r.allow_fixed) {
            bail!("{reason}");
        }
        Ok(())
    }
}

fn scan() -> Result<Vec<Disk>> {
    powershell(include_str!("disks.ps1"))
}

pub fn list() -> Result<()> {
    for d in scan()?.iter().filter(|d| !d.system) {
        emit(
            json!({"event":"disk","id":format!("disk{}",d.number),"number":d.number,
            "model":d.label(),"size":d.size,"volumes":d.volumes,"removable":d.removable,
            "system":false,"bus":d.bus(),"blocked":d.blocked(0,true),"fingerprint":d.fingerprint()}),
        );
    }
    Ok(())
}

fn target(r: &Request) -> Result<Disk> {
    let d = scan()?
        .into_iter()
        .find(|d| d.number == r.number)
        .context("USB drive disconnected. Rescan and select it again.")?;
    d.authorize(r)?;
    Ok(d)
}

fn control(handle: &File, code: u32, buf: &mut [u8]) -> std::io::Result<()> {
    let mut returned = 0;
    let ok = unsafe {
        DeviceIoControl(
            handle.as_raw_handle(),
            code,
            std::ptr::null(),
            0,
            if buf.is_empty() {
                std::ptr::null_mut()
            } else {
                buf.as_mut_ptr().cast()
            },
            buf.len() as u32,
            &mut returned,
            std::ptr::null_mut(),
        )
    };
    if ok == 0 {
        return Err(std::io::Error::last_os_error());
    }
    if returned < buf.len() as u32 {
        return Err(std::io::Error::from(std::io::ErrorKind::UnexpectedEof));
    }
    Ok(())
}

fn check_device(file: &File, number: u32) -> Result<()> {
    let mut info = [0u8; 12];
    control(file, IOCTL_STORAGE_GET_DEVICE_NUMBER, &mut info)?;
    ensure!(
        info[4..8] == number.to_le_bytes(),
        "Windows reassigned this device. Rescan."
    );
    Ok(())
}

fn lock_volumes(d: &Disk) -> Result<Vec<File>> {
    let mut handles = Vec::new();
    for path in &d.paths {
        ensure!(
            path.starts_with(r"\\?\Volume{")
                || (path.starts_with(r"\\.\") && path.len() == 6 && path.ends_with(':')),
            "Unexpected Windows volume path"
        );
        let f = OpenOptions::new()
            .read(true)
            .write(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .open(path)
            .context("Cannot open a USB volume. Close apps using this drive.")?;
        check_device(&f, d.number)?;
        control(&f, FSCTL_LOCK_VOLUME, &mut [])
            .context("Cannot lock a USB volume. Close apps using this drive.")?;
        handles.push(f);
    }
    for f in &handles {
        control(f, FSCTL_DISMOUNT_VOLUME, &mut []).context("Cannot unmount a USB volume")?;
    }
    Ok(handles)
}

fn send(pipe: &mut File, event: Value) -> Result<()> {
    writeln!(pipe, "{event}")?;
    Ok(())
}

fn flash(pipe: &mut File, r: &Request) -> Result<()> {
    let _ = target(r)?;
    let path = app_data()?.join("out").join("stick.img");
    let mut source = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .open(path)
        .context("Build the installer image again")?;
    ensure!(
        source.metadata()?.is_file() && source.metadata()?.len() == r.size && r.size > 0,
        "The image has changed"
    );
    send(
        pipe,
        json!({"event":"step","id":"validate","title":"Checking the installer image"}),
    )?;
    let digest = image::hash_file(&mut source, |n, t| {
        if n % (128 << 20) == 0 || n == t {
            let _ = send(
                pipe,
                json!({"event":"progress","done":n,"total":t,"unit":"bytes"}),
            );
        }
    })?;
    ensure!(
        digest == r.digest,
        "The image changed after the build. Rebuild before writing."
    );
    let d = target(r)?;
    let layout = Layout::inspect(&mut source, d.size)?;
    let mut drive = OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(FILE_FLAG_WRITE_THROUGH)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .open(format!(r"\\.\PhysicalDrive{}", d.number))
        .context("Cannot open the USB. Administrator access is required.")?;
    check_device(&drive, d.number)?;
    let mut length = [0u8; 8];
    control(&drive, IOCTL_DISK_GET_LENGTH_INFO, &mut length)?;
    ensure!(
        u64::from_le_bytes(length) == d.size,
        "USB size changed. Rescan."
    );
    // Re-read identity after opening the handle. A later unplug invalidates that handle
    // instead of letting us silently switch to a replacement with the same drive number.
    let current = target(r)?;
    let locks = lock_volumes(&current)?;
    send(
        pipe,
        json!({"event":"step","id":"write","title":"Writing the USB drive"}),
    )?;
    layout.install(&mut source, &mut drive, |phase, n, t| {
        if phase == "verify" && n == 0 {
            let _ = send(
                pipe,
                json!({"event":"step","id":"verify","title":"Reading the USB drive back"}),
            );
        }
        if n % (64 << 20) == 0 || n == t {
            let _ = send(
                pipe,
                json!({"event":"progress","done":n,"total":t,"unit":"bytes"}),
            );
        }
    })?;
    drop(locks);
    if control(&drive, IOCTL_DISK_UPDATE_PROPERTIES, &mut []).is_err() {
        let _ = send(
            pipe,
            json!({"event":"warn","text":"Readback passed. Reconnect the USB drive to refresh its partitions."}),
        );
    }
    Ok(())
}

pub fn write(session: &str) -> Result<()> {
    ensure!(
        session.len() == 32 && session.bytes().all(|b| b.is_ascii_hexdigit()),
        "Missing installer session"
    );
    let mut pipe = OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION)
        .open(format!(r"\\.\pipe\Anathema-{session}"))
        .context("Open the installer to write a USB drive")?;
    let mut line = String::new();
    BufReader::new((&pipe).take(8192)).read_line(&mut line)?;
    ensure!(line.ends_with('\n'), "Invalid confirmation");
    let req: Request = serde_json::from_str(&line)?;
    match flash(&mut pipe, &req) {
        Ok(()) => send(&mut pipe, json!({"event":"done"})),
        Err(e) => {
            let _ = send(
                &mut pipe,
                json!({"event":"error","code":"write","text":format!("{e:#}")}),
            );
            Err(e)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn selected() -> (Disk, Request) {
        let d = Disk {
            number: 2,
            model: "USB 3".into(),
            size: 64_000_000_000,
            sector: 512,
            removable: true,
            system: false,
            unavailable: false,
            identity: "A".into(),
            layout: "one".into(),
            volumes: vec!["F:".into()],
            paths: vec![],
            virtual_test: false,
            bus: "USB".into(),
        };
        let request = Request {
            number: d.number,
            fingerprint: d.fingerprint(),
            typed: d.label(),
            backup: true,
            size: 30_000_000_000,
            digest: "test".into(),
            allow_fixed: false,
        };
        (d, request)
    }

    #[test]
    fn refuses_replacements_even_with_same_model_and_size() {
        let (mut d, r) = selected();
        d.authorize(&r).unwrap();
        d.identity = "B".into();
        assert!(d.authorize(&r).is_err());
        d.identity = "A".into();
        d.layout = "two".into();
        assert!(d.authorize(&r).is_err());
    }

    #[test]
    fn checks_are_enforced_in_the_writer() {
        let (mut d, mut r) = selected();
        for change in ["system", "fixed", "identity", "sector", "size", "offline"] {
            let (mut bad, _) = selected();
            match change {
                "system" => bad.system = true,
                "fixed" => bad.removable = false,
                "identity" => bad.identity.clear(),
                "sector" => bad.sector = 4096,
                "size" => bad.size = 16_000_000_000,
                _ => bad.unavailable = true,
            }
            assert!(bad.blocked(0, false).is_some());
        }
        // A fixed disk is never allowed, and the virtual flag alone does nothing without the env var.
        let (mut fixed, _) = selected();
        fixed.removable = false;
        fixed.virtual_test = true;
        assert!(fixed.blocked(0, false).is_some() || test_virtual_enabled());
        // Internal drives are only written when the request carries the advanced flag, and a system disk never is.
        let (mut internal, mut internal_request) = selected();
        internal.removable = false;
        internal.bus = "SATA".into();
        internal_request.fingerprint = internal.fingerprint();
        assert!(internal.authorize(&internal_request).is_err());
        internal_request.allow_fixed = true;
        internal.authorize(&internal_request).unwrap();
        internal.system = true;
        assert!(internal.authorize(&internal_request).is_err());
        r.backup = false;
        assert!(d.authorize(&r).is_err());
        r.backup = true;
        r.typed = "usb 3".into();
        assert!(d.authorize(&r).is_err());
        r.typed = d.label();
        r.size = d.size + 1;
        assert!(d.authorize(&r).is_err());
        r.size = d.size;
        d.authorize(&r).unwrap();
        d.model.clear();
        assert_eq!(d.label(), "disk2");
    }
}
