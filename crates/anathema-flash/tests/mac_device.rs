//! A drive is not a file: on a Mac it refuses the flush that files take, and writing one then failed at the very end.
//! This writes to a real block device, a disk image attached without mounting it.
#![cfg(target_os = "macos")]

use anathema_flash::platform;
use std::io::{Read, Seek, SeekFrom, Write};
use std::process::Command;

struct Attached(String);
impl Drop for Attached {
    fn drop(&mut self) {
        let _ = Command::new("/usr/bin/hdiutil").args(["detach", "-force", &self.0]).output();
    }
}

#[test]
fn what_is_written_to_a_drive_can_be_flushed_and_read_back() {
    let t = tempfile::tempdir().unwrap();
    let image = t.path().join("drive.img");
    std::fs::File::create(&image).unwrap().set_len(8 << 20).unwrap();
    let o = Command::new("/usr/bin/hdiutil").args(["attach", "-nomount", "-imagekey", "diskimage-class=CRawDiskImage"]).arg(&image).output().unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let dev = Attached(String::from_utf8_lossy(&o.stdout).split_whitespace().next().unwrap().to_string());
    let raw = dev.0.replace("/dev/disk", "/dev/rdisk");
    let mut f = platform::open_for_write(raw.as_ref(), true).unwrap();
    assert_eq!(platform::geometry(&f).unwrap(), (8 << 20, 512));
    f.write_all(&[0xA5; 1 << 20]).unwrap();
    platform::flush_to_media(&f).unwrap();
    f.seek(SeekFrom::Start(0)).unwrap();
    let mut back = vec![0; 1 << 20];
    f.read_exact(&mut back).unwrap();
    assert!(back.iter().all(|b| *b == 0xA5));
}
