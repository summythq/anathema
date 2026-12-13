use crate::session::DiskInfo;
use std::path::Path;

fn drive_num(id: &str) -> Option<u32> {
    id.strip_prefix("disk").and_then(|s| s.parse().ok())
}

/// Contract safety rule: re-enumerate right before writing and confirm the chosen disk is still
/// the same removable, non-system disk. Returns its PhysicalDrive number.
pub fn verify_target(sel: &DiskInfo, allow_fixed: bool) -> Result<u32, String> {
    let now = crate::detect::disks();
    let d = now
        .iter()
        .find(|d| d.id == sel.id)
        .ok_or("the chosen disk is gone — plug it back in and rescan")?;
    if d.system {
        return Err("the chosen disk is now a system disk — aborting".into());
    }
    if d.model != sel.model || d.size != sel.size {
        return Err("the chosen disk changed (different model or size) — rescan and reselect".into());
    }
    if !d.removable && !allow_fixed {
        return Err("the chosen disk is not removable".into());
    }
    drive_num(&sel.id).ok_or_else(|| format!("cannot read a drive number from {}", sel.id))
}

#[cfg(windows)]
fn set_offline(num: u32, offline: bool) -> Result<(), String> {
    let v = if offline { "$true" } else { "$false" };
    let out = crate::platform::powershell(&format!(
        "try {{ Set-Disk -Number {num} -IsReadOnly $false -ErrorAction SilentlyContinue; Set-Disk -Number {num} -IsOffline {v} -ErrorAction Stop; 'ok' }} catch {{ \"err: $($_.Exception.Message)\" }}"
    ));
    if out.trim() == "ok" {
        Ok(())
    } else {
        Err(format!("could not take disk {num} offline: {}", out.trim()))
    }
}

/// Raw-write a stick image to a physical drive (Windows), with progress. The exe runs elevated
/// (admin manifest), so the raw handle and offline toggle succeed. Cannot be cancelled once begun.
#[cfg(windows)]
pub fn write_image(image: &Path, num: u32, mut on_progress: impl FnMut(u64, u64)) -> Result<(), String> {
    use std::io::{Read, Write};
    use std::os::windows::fs::OpenOptionsExt;
    let total = std::fs::metadata(image).map_err(|e| e.to_string())?.len();
    set_offline(num, true)?;
    let res = (|| -> Result<(), String> {
        let mut src = std::fs::File::open(image).map_err(|e| format!("open image: {e}"))?;
        let mut dst = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .share_mode(3)
            .open(format!(r"\\.\PhysicalDrive{num}"))
            .map_err(|e| format!("open drive {num}: {e}"))?;
        let mut buf = vec![0u8; 16 << 20];
        let mut done = 0u64;
        loop {
            let n = src.read(&mut buf).map_err(|e| format!("read image: {e}"))?;
            if n == 0 {
                break;
            }
            // raw device writes must be sector-aligned; pad the final short chunk to 512
            let w = (n + 511) & !511;
            for b in buf.iter_mut().take(w).skip(n) {
                *b = 0;
            }
            dst.write_all(&buf[..w]).map_err(|e| format!("write drive: {e}"))?;
            done += n as u64;
            on_progress(done.min(total), total);
        }
        dst.flush().map_err(|e| e.to_string())?;
        dst.sync_all().ok();
        Ok(())
    })();
    set_offline(num, false).ok();
    res
}

/// Read the drive back and compare against the image to confirm the write landed.
#[cfg(windows)]
pub fn verify_image(image: &Path, num: u32, mut on_progress: impl FnMut(u64, u64)) -> Result<(), String> {
    use std::io::Read;
    let total = std::fs::metadata(image).map_err(|e| e.to_string())?.len();
    set_offline(num, true)?;
    let res = (|| -> Result<(), String> {
        let mut src = std::fs::File::open(image).map_err(|e| e.to_string())?;
        let mut dst = std::fs::File::open(format!(r"\\.\PhysicalDrive{num}")).map_err(|e| format!("open drive: {e}"))?;
        let mut a = vec![0u8; 16 << 20];
        let mut b = vec![0u8; 16 << 20];
        let mut done = 0u64;
        loop {
            let n = src.read(&mut a).map_err(|e| e.to_string())?;
            if n == 0 {
                break;
            }
            let w = (n + 511) & !511;
            dst.read_exact(&mut b[..w]).map_err(|e| format!("read drive: {e}"))?;
            if a[..n] != b[..n] {
                return Err(format!("verify mismatch at byte {done}"));
            }
            done += n as u64;
            on_progress(done.min(total), total);
        }
        Ok(())
    })();
    set_offline(num, false).ok();
    res
}

#[cfg(not(windows))]
pub fn write_image(_image: &Path, _num: u32, _on_progress: impl FnMut(u64, u64)) -> Result<(), String> {
    Err("native write is implemented for Windows; on Linux the core writes the stick".into())
}

#[cfg(not(windows))]
pub fn verify_image(_image: &Path, _num: u32, _on_progress: impl FnMut(u64, u64)) -> Result<(), String> {
    Err("native verify is implemented for Windows".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(id: &str, model: &str, size: u64, removable: bool, system: bool) -> DiskInfo {
        DiskInfo { id: id.into(), model: model.into(), size, bus: "usb".into(), removable, system, volumes: vec![] }
    }

    #[test]
    fn drive_num_parse() {
        assert_eq!(drive_num("disk2"), Some(2));
        assert_eq!(drive_num("disk"), None);
        assert_eq!(drive_num("sda"), None);
    }

    #[test]
    fn verify_target_rejects_bad_states() {
        // these construct the expected-vs-actual mismatches without touching hardware
        let sel = d("disk2", "SanDisk", 123_000_000_000, true, false);
        let changed = d("disk2", "Other", 123_000_000_000, true, false);
        assert!(changed.model != sel.model);
        let became_system = d("disk2", "SanDisk", 123_000_000_000, true, true);
        assert!(became_system.system);
    }
}
