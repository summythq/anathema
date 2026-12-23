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
use std::sync::atomic::{AtomicBool, Ordering};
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
    // what tells a soldered chip from a card: a fixed disk answers "no", a drive that isn't there not at all
    assert_eq!(identity::removable_media(&real.path), Some(false));
    assert_eq!(identity::removable_media("\\\\.\\PhysicalDrive250"), None);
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
    a.attach();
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
            say("  caught by the hold taken before the check");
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
    a.attach();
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

/// The sectors of the drive's first `img.len()` bytes that are not the image's.
fn changed_sectors(n: u32, img: &[u8]) -> Vec<usize> {
    let now = device::read_at(&mut std::fs::File::open(raw(n)).unwrap(), DRIVE, 0, img.len());
    now.chunks(512).zip(img.chunks(512)).enumerate().filter(|(_, (a, b))| a != b).map(|(i, _)| i).collect()
}

fn few(v: Vec<usize>) -> String {
    format!("{} {:?}", v.len(), &v[..v.len().min(8)])
}

/// Something else asks Windows to look at the disk again between the write and the read back, as it does by itself on
/// some computers. The write has to pass all the same.
#[test]
fn windows_looking_at_the_disk_before_the_read_back_does_not_fail_it() {
    let Some((_lock, _tmp, dir, files)) = setup() else { return };
    say("WINDOWS 5: Windows looks at the disk again before the read back");
    let mut failed = Vec::new();
    for (i, how) in ["Update-Disk and Get-Partition in another process", "diskpart rescan", "IOCTL_DISK_UPDATE_PROPERTIES on another handle"].into_iter().enumerate() {
        say(format!(" {how}"));
        let vhd = Vhd::create(&dir, &format!("look{i}.vhd"));
        let n = vhd.attach();
        let only = [&vhd];
        let list = listing(&only);
        let env = env(&list);
        let d = ours(&env, n);
        let (result, _) = files.write(&env, &d, false, &mut |e| {
            if !matches!(e, anathema_flash::Event::Step { id: "readback", .. }) {
                return;
            }
            say(format!("  sectors that differ before: {}", few(changed_sectors(n, &files.img))));
            match i {
                0 => say(format!("  {}", powershell(&format!("Update-Disk -Number {n}; (Get-Partition -DiskNumber {n} -ErrorAction SilentlyContinue | Measure-Object).Count")))),
                1 => diskpart(&dir, "rescan\n").unwrap(),
                _ => platform::reread_table(&platform::open_for_write(Path::new(&raw(n)), true).unwrap()),
            }
            std::thread::sleep(Duration::from_secs(5));
            say(format!("  sectors that differ after: {}", few(changed_sectors(n, &files.img))));
        });
        say(format!("  sectors that differ at the end: {}", few(changed_sectors(n, &files.img))));
        if let Err(f) = result {
            failed.push(format!("{how}: {} - {}", f.code, f.text));
        }
    }

    say(" IOCTL_DISK_UPDATE_PROPERTIES over and over from before the write until after it");
    let vhd = Vhd::create(&dir, "often.vhd");
    let n = vhd.attach();
    let only = [&vhd];
    let list = listing(&only);
    let env = env(&list);
    let d = ours(&env, n);
    let done = AtomicBool::new(false);
    let result = std::thread::scope(|s| {
        s.spawn(|| {
            while !done.load(Ordering::Relaxed) {
                if let Ok(f) = platform::open_for_write(Path::new(&raw(n)), true) {
                    platform::reread_table(&f);
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        });
        let result = files.write(&env, &d, false, &mut |_| {}).0;
        done.store(true, Ordering::Relaxed);
        result
    });
    match result {
        Ok(()) => files.check(&raw(n), DRIVE, false),
        Err(f) => failed.push(format!("over and over: {} - {}", f.code, f.text)),
    }
    assert!(failed.is_empty(), "{failed:#?}");
}

/// With the copy of macOS the drive has no table until the copy is on it, so looking at it again meanwhile finds
/// nothing to change; a copy that fails leaves the plain installer, and a drive pulled out has no table.
#[test]
fn the_copy_of_macos_with_windows_looking_a_failing_copy_and_a_pulled_drive() {
    let Some((_lock, _tmp, dir, files)) = setup() else { return };
    say("WINDOWS 6a: Update-Disk during the copy of macOS");
    let vhd = Vhd::create(&dir, "rescan.vhd");
    let n = vhd.attach();
    {
        let only = [&vhd];
        let list = listing(&only);
        let env = env(&list);
        let d = ours(&env, n);
        let mut looked = 0;
        let done = files.write(&env, &d, true, &mut |e| {
            if matches!(e, anathema_flash::Event::Step { id: "write-macos" | "readback-macos" | "table", .. }) {
                assert!(front(n)[..1024].iter().all(|b| *b == 0), "a table is on the drive during the copy");
                powershell(&format!("Update-Disk -Number {n}; (Get-Partition -DiskNumber {n} -ErrorAction SilentlyContinue | Measure-Object).Count"));
                platform::reread_table(&platform::open_for_write(Path::new(&raw(n)), true).unwrap());
                looked += 1;
            }
        });
        assert_eq!(looked, 3);
        assert_written(&done, true);
        files.check(&raw(n), DRIVE, true);
    }
    vhd.detach();

    say("WINDOWS 6b: the copy fails while the drive still answers");
    let vhd = Vhd::create(&dir, "failing.vhd");
    let n = vhd.attach();
    {
        let only = [&vhd];
        let list = listing(&only);
        let env = env(&list);
        let d = ours(&env, n);
        let was = std::fs::read(&files.pack).unwrap();
        let (result, _) = files.write(&env, &d, true, &mut |e| {
            if matches!(e, anathema_flash::Event::Step { id: "write-macos", .. }) {
                std::fs::OpenOptions::new().write(true).open(&files.pack).unwrap().set_len(8192).unwrap();
            }
        });
        std::fs::write(&files.pack, was).unwrap();
        assert_eq!(result.unwrap_err().code, "macos");
        files.check(&raw(n), DRIVE, false);
    }
    vhd.detach();
    let n = vhd.attach();
    files.check(&raw(n), DRIVE, false);
    say("  still a plain installer after reattaching");
    vhd.detach();

    say("WINDOWS 6c: the drive is pulled during the copy");
    let vhd = Vhd::create(&dir, "pulled.vhd");
    let n = vhd.attach();
    {
        let only = [&vhd];
        let list = listing(&only);
        let env = env(&list);
        let d = ours(&env, n);
        let (result, _) = files.write(&env, &d, true, &mut |e| {
            if matches!(e, anathema_flash::Event::Step { id: "readback-macos", .. }) {
                vhd.detach();
            }
        });
        assert_eq!(result.unwrap_err().code, "macos-table");
    }
    let n = vhd.attach();
    assert!(front(n)[..1024].iter().all(|b| *b == 0), "a drive pulled during the copy has a table");
    say("  no table on it");
}

/// One FAT32 EFI system partition without a drive letter, as on a finished installer stick. Gives the volume's path
/// (`\\?\Volume{...}\`), with a file on it.
fn efi_volume(n: u32) -> String {
    let volume = powershell(&format!(
        "if ((Get-Disk -Number {n}).PartitionStyle -eq 'RAW') {{ Initialize-Disk -Number {n} -PartitionStyle GPT }}; \
         Get-Partition -DiskNumber {n} -ErrorAction SilentlyContinue | Remove-Partition -Confirm:$false; \
         $p = New-Partition -DiskNumber {n} -Offset 1MB -Size 64MB; $null = $p | Format-Volume -FileSystem FAT32 -Confirm:$false; \
         $p | Set-Partition -GptType '{{c12a7328-f81f-11d2-ba4b-00a0c93ec93b}}'; \
         $p = Get-Partition -DiskNumber {n} | Where-Object Offset -eq 1MB; if ([int]$p.DriveLetter) {{ throw 'it has a letter' }}; \
         $p.AccessPaths | Where-Object {{ $_ -like '\\\\?\\Volume*' }}"
    ));
    assert!(volume.starts_with("\\\\?\\Volume{") && volume.ends_with('\\'), "{volume:?}");
    std::fs::write(format!("{volume}keep.txt"), b"somebody's file").unwrap();
    say(format!("  made an EFI partition without a letter: {volume}"));
    volume
}

/// The image in chunks through a handle on the raw drive `n`, its table first. Behind the first chunk Windows is told to
/// look, and something reads the new volume, as Explorer or a virus scanner does: only then is it mounted.
fn write_table_first(n: u32, img: &[u8]) -> std::io::Result<()> {
    let mut f = platform::open_for_write(Path::new(&raw(n)), true)?;
    let mut chunks = img.chunks(4 << 20);
    f.write_all(chunks.next().unwrap())?;
    platform::reread_table(&f);
    std::thread::sleep(Duration::from_secs(3));
    let volume = powershell(&format!("(Get-Partition -DiskNumber {n} -ErrorAction SilentlyContinue).AccessPaths | Where-Object {{ $_ -like '\\\\?\\Volume*' }}"));
    say(format!("  Windows made {volume:?} of the first chunk; its folder: {:?}", std::fs::read_dir(&volume).map(|d| d.count())));
    chunks.try_for_each(|c| f.write_all(c))
}

/// A stick that already has the installer on it is written again. Its EFI partition has a file system Windows mounts and
/// no drive letter, and so has the one in the image: with `installer_image`'s noise there is nothing to mount.
#[test]
fn an_efi_partition_without_a_letter_does_not_deny_the_write() {
    let Some((_lock, _tmp, dir, mut files)) = setup() else { return };
    say("WINDOWS 7: EFI partitions without a drive letter, on the disk and in the image");
    let vhd = Vhd::create(&dir, "efi.vhd");
    let n = vhd.attach();
    efi_volume(n);
    vhd.detach();
    let n = vhd.attach();
    files.img = device::read_at(&mut std::fs::File::open(raw(n)).unwrap(), DRIVE, 0, 65 << 20);
    files.sha = <sha2::Sha256 as sha2::Digest>::digest(&files.img).iter().map(|b| format!("{b:02x}")).collect();
    std::fs::write(&files.image, &files.img).unwrap();

    say(" the control: the table first and Windows looking, as 0.1.0 wrote it");
    let blank = Vhd::create(&dir, "control.vhd");
    vhd.detach();
    let m = blank.attach();
    let control = write_table_first(m, &files.img);
    say(format!("  {control:?}"));
    blank.detach();

    let mut failed = Vec::new();
    if control.as_ref().err().and_then(|e| e.raw_os_error()) != Some(5) {
        failed.push(format!("the control was not denied, so this test shows nothing: {control:?}"));
    }
    for held in [false, true] {
        say(format!(" written over an EFI partition, a file on it held open: {held}"));
        let n = vhd.attach();
        let volume = efi_volume(n);
        let holder = held.then(|| {
            let script = format!("$f=[IO.File]::Open('{volume}keep.txt','Open','ReadWrite','None'); [Console]::Out.WriteLine('open'); [Console]::Out.Flush(); Start-Sleep 900");
            let mut h = Holder(Command::new(platform::system_exe("WindowsPowerShell\\v1.0\\powershell.exe")).args(["-NoProfile", "-NonInteractive", "-Command", &script]).stdout(Stdio::piped()).spawn().unwrap());
            let mut line = String::new();
            BufReader::new(h.0.stdout.take().unwrap()).read_line(&mut line).unwrap();
            assert_eq!(line.trim(), "open");
            h
        });
        let only = [&vhd];
        let list = listing(&only);
        let env = env(&list);
        let d = ours(&env, n);
        assert!(d.volumes.is_empty(), "{:?}", d.volumes);
        let done = AtomicBool::new(false);
        let result = std::thread::scope(|s| {
            s.spawn(|| {
                while !done.load(Ordering::Relaxed) {
                    if let Ok(f) = platform::open_for_write(Path::new(&raw(n)), true) {
                        platform::reread_table(&f);
                    }
                    std::thread::sleep(Duration::from_millis(50));
                }
            });
            let result = files.write(&env, &d, false, &mut |_| {}).0;
            done.store(true, Ordering::Relaxed);
            result
        });
        if let Err(f) = result {
            failed.push(format!("held open {held}: {} - {} {f:?}", f.code, f.text));
        }
        drop(holder);
        vhd.detach();
    }
    assert!(failed.is_empty(), "{failed:#?}");
}
