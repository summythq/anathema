//! The writer against real Windows block devices: fixed-size VHDs made and attached with diskpart. Everything runs the
//! library's own flow with the real handles; only the listing is changed, to offer the virtual disk the test made (which
//! the program itself refuses, as it is no USB drive). Needs an elevated administrator.
#![cfg(windows)]

mod device;

use anathema_flash::disks::{self, Disk};
use anathema_flash::flow::Env;
use anathema_flash::{identity, platform};
use device::{assert_written, changed_nothing, logged, say, skip, Files, DRIVE};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

/// Virtual disks and drive letters belong to the machine, so one test at a time.
fn alone() -> MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

fn powershell(script: &str) -> String {
    let script = format!("$ErrorActionPreference='Stop'; $ProgressPreference='SilentlyContinue'; {script}");
    let o = Command::new(platform::system_exe("WindowsPowerShell\\v1.0\\powershell.exe")).args(["-NoProfile", "-NonInteractive", "-Command", &script]).output().unwrap();
    assert!(o.status.success(), "powershell failed: {script}\n{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
    String::from_utf8_lossy(&o.stdout).trim().to_string()
}

fn diskpart(dir: &Path, script: &str) -> Result<(), String> {
    let file = dir.join("diskpart.txt");
    std::fs::write(&file, script).unwrap();
    let o = Command::new(platform::system_exe("diskpart.exe")).arg("/s").arg(&file).output().map_err(|e| e.to_string())?;
    o.status.success().then_some(()).ok_or_else(|| String::from_utf8_lossy(&o.stdout).into_owned())
}

/// A VHD file, detached when it goes out of scope, also after a failure.
struct Vhd {
    path: PathBuf,
    dir: PathBuf,
}

impl Drop for Vhd {
    fn drop(&mut self) {
        let _ = diskpart(&self.dir, &format!("select vdisk file=\"{}\"\ndetach vdisk\n", self.path.display()));
    }
}

impl Vhd {
    fn create(dir: &Path, name: &str) -> Vhd {
        let v = Vhd { path: dir.join(name), dir: dir.into() };
        diskpart(dir, &format!("create vdisk file=\"{}\" maximum={} type=fixed\n", v.path.display(), DRIVE >> 20)).unwrap();
        v
    }

    fn attach(&self) -> u32 {
        diskpart(&self.dir, &format!("select vdisk file=\"{}\"\nattach vdisk\n", self.path.display())).unwrap();
        for _ in 0..30 {
            if let Some(n) = self.number() {
                powershell(&format!("if ((Get-Disk -Number {n}).IsOffline) {{ Set-Disk -Number {n} -IsOffline $false }}; if ((Get-Disk -Number {n}).IsReadOnly) {{ Set-Disk -Number {n} -IsReadOnly $false }}"));
                return n;
            }
            std::thread::sleep(Duration::from_secs(1));
        }
        panic!("Get-Disk shows no disk for {}", self.path.display());
    }

    fn detach(&self) {
        diskpart(&self.dir, &format!("select vdisk file=\"{}\"\ndetach vdisk\n", self.path.display())).unwrap();
    }

    /// The disk number Get-Disk gives for this image file, only when that disk is this virtual disk.
    fn number(&self) -> Option<u32> {
        let out = powershell(&format!(
            "Get-Disk | Where-Object {{ $_.Location -eq '{}' }} | ForEach-Object {{ '{{0}}|{{1}}|{{2}}|{{3}}|{{4}}' -f $_.Number, $_.Size, $_.LogicalSectorSize, $_.BusType, ($_.IsSystem -or $_.IsBoot) }}",
            self.path.display()
        ));
        if out.is_empty() {
            return None;
        }
        let w: Vec<&str> = out.split('|').collect();
        // before any write: the virtual disk just made, of its size, and not the system's
        assert_eq!(w[1..], [DRIVE.to_string().as_str(), "512", "File Backed Virtual", "False"], "not the test's virtual disk: {out}");
        Some(w[0].parse().unwrap())
    }
}

/// The library's listing, with the virtual disks of these files offered as removable. Nothing else is touched.
fn listing<'a>(vhds: &'a [&'a Vhd]) -> impl Fn() -> Result<Vec<Disk>, String> + 'a {
    move || {
        let ours: Vec<String> = vhds.iter().filter_map(|v| v.number()).map(|n| format!("PhysicalDrive{n}")).collect();
        let mut all = disks::list()?;
        for d in &mut all {
            d.removable = ours.contains(&d.id);
        }
        Ok(all)
    }
}

/// The program's own environment with that listing: real hold, real release, real device.
fn env<'a>(list: &'a dyn Fn() -> Result<Vec<Disk>, String>) -> Env<'a> {
    let system = Env::system();
    Env { list, release: system.release, dest: system.dest, hold: system.hold }
}

fn ours(env: &Env, n: u32) -> Disk {
    let d = (env.list)().unwrap().into_iter().find(|d| d.id == format!("PhysicalDrive{n}")).expect("the virtual disk is not listed");
    assert!(d.removable && !d.system);
    say(format!("  listed: {} path={} model={:?} serial={:?} attachment={:?} size={} volumes={:?}", d.id, d.path, d.model, d.serial, d.attachment, d.size, d.volumes));
    d
}

/// A partition table with one volume per file system, each with a letter and a file. Gives the files.
fn fill(n: u32, style: &str, systems: &[&str]) -> Vec<String> {
    powershell(&format!("if ((Get-Disk -Number {n}).PartitionStyle -eq 'RAW') {{ Initialize-Disk -Number {n} -PartitionStyle {style} }}"));
    let files: Vec<String> = systems
        .iter()
        .map(|fs| {
            let letter = powershell(&format!(
                "$p = New-Partition -DiskNumber {n} -Size 600MB -AssignDriveLetter; $null = $p | Format-Volume -FileSystem {fs} -Confirm:$false; (Get-Partition -DiskNumber {n} -PartitionNumber $p.PartitionNumber).DriveLetter"
            ));
            let file = format!("{letter}:\\keep.txt");
            std::fs::write(&file, b"somebody's file").unwrap();
            say(format!("  made {fs} volume {letter}: ({style})"));
            file
        })
        .collect();
    files
}

fn raw(n: u32) -> String {
    format!("\\\\.\\PhysicalDrive{n}")
}

fn front(n: u32) -> Vec<u8> {
    device::read_at(&mut std::fs::File::open(raw(n)).unwrap(), DRIVE, 0, 34 * 512)
}

fn setup() -> Option<(MutexGuard<'static, ()>, tempfile::TempDir, PathBuf, Files)> {
    if !platform::is_elevated() {
        skip("this is not an elevated administrator, so no virtual disk can be attached");
        return None;
    }
    let lock = alone();
    let base = std::env::var_os("RUNNER_TEMP").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    let tmp = tempfile::tempdir_in(base).unwrap();
    // the long form, which is how Get-Disk says where the image is
    let dir = PathBuf::from(tmp.path().canonicalize().unwrap().display().to_string().trim_start_matches("\\\\?\\"));
    let files = Files::in_dir(&dir);
    Some((lock, tmp, dir, files))
}

#[test]
fn a_disk_with_volumes_is_written_and_stays_written_after_reattaching() {
    let Some((_lock, _tmp, dir, files)) = setup() else { return };
    say("WINDOWS 1: a disk with NTFS and FAT32 volumes");
    let vhd = Vhd::create(&dir, "a.vhd");
    let n = vhd.attach();
    let kept = fill(n, "GPT", &["NTFS", "FAT32"]);

    say(" the program itself refuses a disk that is not USB");
    let before = front(n);
    let system = Env::system();
    let real = (system.list)().unwrap().into_iter().find(|d| d.id == format!("PhysicalDrive{n}")).unwrap();
    assert!(!real.removable, "a virtual disk is listed as removable: {real:?}");
    let (result, events) = files.write(&system, &real, false, &mut |_| {});
    assert_eq!(result.unwrap_err().code, "internal-disk");
    assert!(changed_nothing(&events));
    assert_eq!(front(n), before);
    assert!(kept.iter().all(|f| std::fs::read(f).unwrap() == b"somebody's file"));

    say(" hold, open by the device path, identity and geometry of the handle");
    let only = [&vhd];
    let list = listing(&only);
    let env = env(&list);
    let d = ours(&env, n);
    let held = (env.hold)(&d).unwrap();
    held.still_there(&d).unwrap();
    let w = (env.dest)(&d).open(files.img.len() as u64).unwrap();
    assert_eq!(w.identity().unwrap(), d.identity());
    assert_eq!(identity::of_path(&d.path).unwrap(), d.identity());
    assert_eq!(w.geometry().unwrap(), (DRIVE, 512));
    assert_eq!((d.size, d.sector), (DRIVE, 512));
    drop((w, held));

    say(" the write with the copy of macOS");
    assert_written(&files.write(&env, &d, true, &mut |_| {}), true);
    files.check(&raw(n), DRIVE, true);
    say(" compared: image, pack and both tables are right");

    vhd.detach();
    let n = vhd.attach();
    files.check(&raw(n), DRIVE, true);
    say(" detached, attached again and compared: still right");
    say(format!("  Windows sees: {}", powershell(&format!("(Get-Partition -DiskNumber {n} | ForEach-Object {{ '{{0}}:{{1}}:{{2}}' -f $_.PartitionNumber, $_.Size, $_.DriveLetter }}) -join ' '"))));

    say(" written again over its own result, without the copy");
    let d = ours(&env, n);
    assert_written(&files.write(&env, &d, false, &mut |_| {}), false);
    files.check(&raw(n), DRIVE, false);
}

#[test]
fn a_disk_swapped_during_the_image_check_is_refused_and_left_alone() {
    let Some((_lock, _tmp, dir, files)) = setup() else { return };

    say("WINDOWS 2a: swapped for a copy of itself (same size, id and contents) during the check");
    let a = Vhd::create(&dir, "a.vhd");
    let n = a.attach();
    let kept = fill(n, "GPT", &["NTFS"]);
    a.detach();
    let b = Vhd { path: dir.join("twin.vhd"), dir: dir.clone() };
    std::fs::copy(&a.path, &b.path).unwrap();
    let n = a.attach();
    say(" a handle held on the disk does not answer for what is plugged in next, at the same path");
    {
        let both = [&a, &b];
        let list = listing(&both);
        let env = env(&list);
        for (what, next) in [("the same disk attached again", &a), ("its twin", &b)] {
            let d = ours(&env, a.number().unwrap());
            let held = (env.hold)(&d).unwrap();
            held.still_there(&d).unwrap();
            a.detach();
            next.attach();
            // `d` is passed as it was, so the path compares equal and only the handle can tell
            let why = held.still_there(&d).expect_err("the held handle answers for a disk that replaced its own");
            say(format!("  {what}: {why}"));
            next.detach();
            a.attach();
        }
    }
    let n = a.number().unwrap();
    let before = front(n);
    {
        let both = [&a, &b];
        let list = listing(&both);
        let env = env(&list);
        let d = ours(&env, n);
        let mut swapped = false;
        let (result, events) = files.write(&env, &d, false, &mut |e| {
            if !swapped && matches!(e, anathema_flash::Event::Step { id: "verify-image", .. }) {
                swapped = true;
                a.detach();
                let m = b.attach();
                let now = listing(&both)().unwrap().into_iter().find(|d| d.id == format!("PhysicalDrive{m}")).unwrap();
                say(format!("  swapped: the listing shows {} drive as before", if anathema_flash::safety::Picked::of(&now) == anathema_flash::safety::Picked::of(&d) { "the SAME" } else { "a DIFFERENT" }));
            }
        });
        assert!(swapped);
        assert_eq!(result.unwrap_err().code, "disk-changed");
        assert!(changed_nothing(&events));
        if logged(&events, "not the one plugged in now") {
            say("  caught by the handle held during the check");
        }
    }
    let m = b.number().unwrap();
    assert_eq!(front(m), before, "the second disk was changed");
    let letter = powershell(&format!("(Get-Partition -DiskNumber {m} | Where-Object DriveLetter).DriveLetter"));
    let file = format!("{letter}{}", &kept[0][1..]);
    assert_eq!(std::fs::read(file).unwrap(), b"somebody's file");
    say("  the second disk is untouched: table, volume and file");
    drop(b);

    say("WINDOWS 2b: swapped for another blank disk of the same size during the check");
    let other = Vhd::create(&dir, "other.vhd");
    let m = other.attach();
    let mark = vec![0x5Au8; 1 << 20];
    {
        let mut f = platform::open_for_write(Path::new(&raw(m)), true).unwrap();
        f.write_all(&mark).unwrap();
        f.sync_all().unwrap();
    }
    other.detach();
    let data = |v: &Vhd| {
        let mut all = Vec::new();
        std::fs::File::open(&v.path).unwrap().take(DRIVE).read_to_end(&mut all).unwrap();
        <sha2::Sha256 as sha2::Digest>::digest(&all)
    };
    let was = data(&other);
    let n = a.attach();
    {
        let both = [&a, &other];
        let list = listing(&both);
        let env = env(&list);
        let d = ours(&env, n);
        let mut swapped = false;
        let (result, events) = files.write(&env, &d, false, &mut |e| {
            if !swapped && matches!(e, anathema_flash::Event::Step { id: "verify-image", .. }) {
                swapped = true;
                a.detach();
                other.attach();
            }
        });
        assert!(swapped);
        let code = result.unwrap_err().code;
        assert!(code == "disk-changed" || code == "disk-gone", "{code}");
        assert!(changed_nothing(&events));
    }
    other.detach();
    assert!(data(&other) == was, "the second disk was changed");
    say("  the second disk is untouched: every byte");
}

struct Holder(Child);
impl Drop for Holder {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn a_volume_another_process_keeps_open_is_still_written() {
    let Some((_lock, _tmp, dir, files)) = setup() else { return };
    say("WINDOWS 3: an MBR FAT32 volume with a file another process holds open");
    let vhd = Vhd::create(&dir, "busy.vhd");
    let n = vhd.attach();
    let kept = fill(n, "MBR", &["FAT32"]);
    let script = format!("$f=[IO.File]::Open('{}','Open','ReadWrite','None'); [Console]::Out.WriteLine('open'); [Console]::Out.Flush(); Start-Sleep 900", kept[0]);
    let mut holder = Holder(Command::new(platform::system_exe("WindowsPowerShell\\v1.0\\powershell.exe")).args(["-NoProfile", "-NonInteractive", "-Command", &script]).stdout(Stdio::piped()).spawn().unwrap());
    let mut line = String::new();
    BufReader::new(holder.0.stdout.take().unwrap()).read_line(&mut line).unwrap();
    assert_eq!(line.trim(), "open");

    let only = [&vhd];
    let list = listing(&only);
    let env = env(&list);
    let d = ours(&env, n);
    assert_written(&files.write(&env, &d, true, &mut |_| {}), true);
    assert!(holder.0.try_wait().unwrap().is_none(), "the other process ended before the write did");
    files.check(&raw(n), DRIVE, true);
    drop(holder);
    vhd.detach();
    let n = vhd.attach();
    files.check(&raw(n), DRIVE, true);
    say(" written while held open, and still right after reattaching");
}

#[test]
fn a_blank_disk_is_written() {
    let Some((_lock, _tmp, dir, files)) = setup() else { return };
    say("WINDOWS 4: a blank disk, no partition table and no volume");
    let vhd = Vhd::create(&dir, "blank.vhd");
    let n = vhd.attach();
    let only = [&vhd];
    let list = listing(&only);
    let env = env(&list);
    let d = ours(&env, n);
    assert!(d.volumes.is_empty() && d.partitions.is_empty(), "{d:?}");
    assert_written(&files.write(&env, &d, true, &mut |_| {}), true);
    files.check(&raw(n), DRIVE, true);
    vhd.detach();
    let n = vhd.attach();
    files.check(&raw(n), DRIVE, true);
    say(" written, and still right after reattaching");
}
