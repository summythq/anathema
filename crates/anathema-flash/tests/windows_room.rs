//! "Make room for macOS" against real Windows: virtual disks made and attached with diskpart, real NTFS on them, and the
//! program's own questions, check, resize and read back. Only what a virtual disk says about itself is changed: that it
//! is an NVMe drive Windows is on. Needs an elevated administrator.
#![cfg(windows)]

use anathema_flash::event::Event;
use anathema_flash::room::{self, Env, Facts, Limits, Part, Request, Table};
use anathema_flash::{platform, room_windows};
use sha2::{Digest, Sha256};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

const MIB: u64 = 1 << 20;
const GB: u64 = 1_000_000_000;

fn say(t: impl AsRef<str>) {
    let _ = writeln!(std::io::stderr(), "[room] {}", t.as_ref());
}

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

fn diskpart(dir: &Path, script: &str) {
    let file = dir.join(format!("diskpart-{:?}.txt", std::thread::current().id()));
    std::fs::write(&file, script).unwrap();
    let o = Command::new(platform::system_exe("diskpart.exe")).arg("/s").arg(&file).output().unwrap();
    assert!(o.status.success(), "diskpart failed: {script}\n{}", String::from_utf8_lossy(&o.stdout));
}

/// A VHD that grows as it is written, detached when it goes out of scope, also after a failure.
struct Vhd {
    path: PathBuf,
    dir: PathBuf,
}

impl Drop for Vhd {
    fn drop(&mut self) {
        let file = self.dir.join("drop.txt");
        if std::fs::write(&file, format!("select vdisk file=\"{}\"\ndetach vdisk\n", self.path.display())).is_ok() {
            let _ = Command::new(platform::system_exe("diskpart.exe")).arg("/s").arg(file).output();
        }
        let _ = std::fs::remove_file(&self.path);
    }
}

impl Vhd {
    fn create(dir: &Path, name: &str, mib: u64) -> Vhd {
        let v = Vhd { path: dir.join(name), dir: dir.into() };
        diskpart(dir, &format!("create vdisk file=\"{}\" maximum={mib} type=expandable\n", v.path.display()));
        v
    }

    fn copy(&self, name: &str) -> Vhd {
        let v = Vhd { path: self.dir.join(name), dir: self.dir.clone() };
        std::fs::copy(&self.path, &v.path).unwrap();
        v
    }

    fn attach(&self) -> u32 {
        diskpart(&self.dir, &format!("select vdisk file=\"{}\"\nattach vdisk\n", self.path.display()));
        for _ in 0..30 {
            let n = powershell(&format!(
                "Get-Disk | Where-Object {{ $_.Location -eq '{}' }} | ForEach-Object {{ if ($_.IsSystem -or $_.IsBoot -or [string]$_.BusType -ne 'File Backed Virtual') {{ throw 'not the test''s disk' }}; if ($_.IsOffline) {{ Set-Disk -Number $_.Number -IsOffline $false }}; $_.Number }}",
                self.path.display()
            ));
            if let Ok(n) = n.parse() {
                return n;
            }
            std::thread::sleep(Duration::from_secs(1));
        }
        panic!("Get-Disk shows no disk for {}", self.path.display());
    }

    fn detach(&self) {
        diskpart(&self.dir, &format!("select vdisk file=\"{}\"\ndetach vdisk\n", self.path.display()));
    }
}

/// A new NTFS (or other) volume on disk `n`; gives its letter.
fn volume(n: u32, mib: Option<u64>, fs: &str) -> String {
    let size = mib.map(|m| format!("-Size {}", m * MIB)).unwrap_or_else(|| "-UseMaximumSize".into());
    let letter = powershell(&format!(
        "$p = New-Partition -DiskNumber {n} {size} -AssignDriveLetter; $null = $p | Format-Volume -FileSystem {fs} -Confirm:$false; (Get-Partition -DiskNumber {n} -PartitionNumber $p.PartitionNumber).DriveLetter"
    ));
    assert_eq!(letter.len(), 1, "{letter:?}");
    letter
}

fn init(n: u32, style: &str) {
    powershell(&format!("if ((Get-Disk -Number {n}).PartitionStyle -eq 'RAW') {{ Initialize-Disk -Number {n} -PartitionStyle {style} }}"));
}

/// A file of bytes that are not all the same, so that a block moved to the wrong place shows.
fn file(path: &str, mib: u64, seed: u64) {
    let mut f = std::fs::File::create(path).unwrap();
    let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    let mut block = vec![0u8; MIB as usize];
    for _ in 0..mib {
        for chunk in block.chunks_mut(8) {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            chunk.copy_from_slice(&x.to_le_bytes());
        }
        f.write_all(&block).unwrap();
    }
    f.sync_all().unwrap();
}

fn digest(path: &str) -> String {
    let mut f = std::fs::File::open(path).unwrap_or_else(|e| panic!("{path}: {e}"));
    let mut h = Sha256::new();
    let mut block = vec![0u8; MIB as usize];
    loop {
        let n = f.read(&mut block).unwrap();
        if n == 0 {
            break h.finalize().iter().map(|b| format!("{b:02x}")).collect();
        }
        h.update(&block[..n]);
    }
}

/// The files of the volumes on disk `n` by partition offset, so that they are found again whatever letter they get.
fn hashes(n: u32) -> Vec<(u64, String, String)> {
    let roots = powershell(&format!("Get-Partition -DiskNumber {n} | Where-Object DriveLetter | ForEach-Object {{ '{{0}} {{1}}' -f $_.Offset, $_.DriveLetter }}"));
    let mut out = Vec::new();
    for line in roots.lines() {
        let (offset, letter) = line.trim().split_once(' ').unwrap();
        for e in std::fs::read_dir(format!("{letter}:\\")).unwrap() {
            let e = e.unwrap();
            if e.file_type().unwrap().is_file() {
                out.push((offset.parse().unwrap(), e.file_name().to_string_lossy().into_owned(), digest(&e.path().display().to_string())));
            }
        }
    }
    out.sort();
    out
}

fn scan(n: u32) -> String {
    powershell(&format!("Get-Partition -DiskNumber {n} | Where-Object DriveLetter | ForEach-Object {{ '{{0}}:{{1}}' -f $_.DriveLetter, (Get-Volume -Partition $_ | Repair-Volume -Scan) }}"))
}

/// What the drive says, with the virtual disk passed off as the drive Windows is on. Nothing else is touched.
fn pretend(n: u32) -> Result<Facts, String> {
    let mut f = room_windows::facts(Some(&[n]))?;
    for d in &mut f.drives {
        assert_eq!((d.number, d.bus.as_str()), (n, "file backed virtual"), "not the test's disk");
        d.bus = "nvme".into();
        d.windows = true;
        (d.external, d.serial) = (false, "test".into());
    }
    (f.restart_pending, f.on_battery) = (false, false);
    Ok(f)
}

/// Sizes small enough for a disk that is filled in seconds.
fn small() -> Limits {
    Limits { need: 1500 * MIB, leave: 256 * MIB, keep_free: 100 * MIB, suggest: 2 * GB, beside: 1500 * MIB }
}

fn make(n: u32, limits: Limits, req: &Request, on: &mut (dyn FnMut(&Event) + Send)) -> (Result<(), anathema_flash::event::Failure>, Vec<Event>) {
    let look = || pretend(n);
    let env = Env { facts: &look, check: &room_windows::check, resize: &room_windows::resize, table: &room_windows::table, limits };
    let mut events = Vec::new();
    let r = room::make(&env, req, &mut |e: Event| {
        say(format!("  {}", e.to_json()));
        on(&e);
        events.push(e);
    });
    if let Err(f) = &r {
        say(format!("  {} wrote={} {} {} | {}", f.code, f.wrote, f.text, f.hint, f.details));
    }
    (r, events)
}

/// The listing's answer for the volume with this letter.
fn offered(n: u32, limits: Limits, letter: &str) -> serde_json::Value {
    let facts = pretend(n).unwrap();
    let all = room::describe(&facts, &limits);
    let one = all.into_iter().find(|r| r["letter"] == letter).unwrap_or_else(|| panic!("{letter}: not listed, {facts:?}"));
    say(format!("  listed: {one}"));
    one
}

fn request(n: u32, room: &serde_json::Value, bytes: u64) -> Request {
    Request { disk: n, volume: room["volume"].as_str().unwrap().into(), bytes, confirm: room["confirm"].as_str().unwrap().into(), backup: true, recovery_key: room["bitlocker"] == true }
}

fn part(n: u32, letter: &str) -> Part {
    pretend(n).unwrap().drives.remove(0).parts.into_iter().find(|p| p.letter == letter).unwrap()
}

fn table(n: u32) -> Table {
    room_windows::table(&pretend(n).unwrap().drives[0]).unwrap()
}

/// The first 34 and the last 33 sectors of the disk: both tables, byte for byte.
fn both_tables(n: u32) -> (Vec<u8>, Vec<u8>) {
    let d = pretend(n).unwrap().drives.remove(0);
    assert_eq!(d.sector, 512);
    let mut f = std::fs::File::open(&d.path).unwrap();
    let mut read = |at: u64, len: usize| {
        let mut b = vec![0; len];
        f.seek(SeekFrom::Start(at)).unwrap();
        f.read_exact(&mut b).unwrap();
        b
    };
    (read(0, 34 * 512), read(d.size - 33 * 512, 33 * 512))
}

/// Outside this partition's last sector and the two checksums, nothing in either table differs.
fn only_those_bytes(before: &(Vec<u8>, Vec<u8>), after: &(Vec<u8>, Vec<u8>), number: u32) {
    let entry = (number as usize - 1) * 128;
    let allowed = |at: usize, entries: usize, header: usize| (header + 16..header + 20).contains(&at) || (header + 88..header + 92).contains(&at) || (entries + entry + 40..entries + entry + 48).contains(&at);
    for (what, a, b, entries, header) in [("primary", &before.0, &after.0, 1024, 512), ("backup", &before.1, &after.1, 0, 32 * 512)] {
        let changed: Vec<usize> = (0..a.len()).filter(|&i| a[i] != b[i]).collect();
        say(format!("  {what} table: bytes changed {changed:?}"));
        assert!(!changed.is_empty() && changed.iter().all(|&at| allowed(at, entries, header)), "{what}: {changed:?}");
    }
}

fn setup() -> Option<(MutexGuard<'static, ()>, tempfile::TempDir, PathBuf)> {
    if !platform::is_elevated() {
        assert!(std::env::var("ANATHEMA_DEVICE_TESTS").as_deref() != Ok("required"), "required here, but this is not an elevated administrator");
        say("SKIPPED: not an elevated administrator");
        return None;
    }
    let lock = alone();
    let base = std::env::var_os("RUNNER_TEMP").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    let tmp = tempfile::tempdir_in(base).unwrap();
    let dir = PathBuf::from(tmp.path().canonicalize().unwrap().display().to_string().trim_start_matches("\\\\?\\"));
    Some((lock, tmp, dir))
}

#[test]
fn a_real_size_windows_drive_gives_150_gb_and_keeps_every_file() {
    let Some((_lock, _tmp, dir)) = setup() else { return };
    say("ROOM 1: a 180 GiB NTFS partition, the program's own limits");
    let vhd = Vhd::create(&dir, "real.vhd", 200_000);
    let n = vhd.attach();
    init(n, "GPT");
    let c = volume(n, Some(180 * 1024), "NTFS");
    file(&format!("{c}:\\keep-a.bin"), 64, 1);
    file(&format!("{c}:\\keep-b.bin"), 3, 2);

    say(" what the virtual disk says of itself is refused");
    let real = room_windows::facts(Some(&[n])).unwrap();
    let said = room::describe(&Facts { drives: real.drives.iter().cloned().map(|mut d| { d.windows = true; d }).collect(), ..real.clone() }, &Limits::default());
    assert!(!said.is_empty() && said.iter().all(|r| r["reason"] == "not-internal"), "{said:?}");
    assert!(room::describe(&real, &Limits::default()).is_empty(), "a disk Windows is not on is listed");

    let l = Limits::default();
    let room = offered(n, l, &c);
    assert_eq!(room["ok"], true, "{room}");
    assert_eq!(room["least"], 114 * GB);
    assert_eq!(room["suggest"], 150 * GB, "{room}");

    let (files, tables, was) = (hashes(n), both_tables(n), part(n, &c));
    let (r, events) = make(n, l, &request(n, &room, 150 * GB), &mut |_| {});
    r.unwrap();
    assert_eq!(events.last(), Some(&Event::Done));
    let is = part(n, &c);
    assert_eq!(is.offset, was.offset);
    assert!(was.size - is.size >= 150 * GB && was.size - is.size <= 150 * GB + MIB, "{} -> {}", was.size, is.size);
    only_those_bytes(&tables, &both_tables(n), was.number);
    assert_eq!(hashes(n), files);
    say(" a second look finds the room and offers no second shrink");
    assert_eq!(offered(n, l, &c)["reason"], "already");
    let (r, _) = make(n, l, &request(n, &room, 150 * GB), &mut |_| {});
    assert!(matches!(r.unwrap_err().code.as_str(), "already" | "room-changed"));
    assert_eq!(part(n, &c), is);
    vhd.detach();
    let n = vhd.attach();
    assert_eq!(hashes(n), files);
    say(format!("  after reattaching: files the same, {}", scan(n)));
}

/// Two volumes, the first one with its files at its far end, so that Windows has to move them.
fn filled(dir: &Path, name: &str, keep_mib: u64) -> (Vhd, Vec<(u64, String, String)>) {
    let vhd = Vhd::create(dir, name, 4096);
    let n = vhd.attach();
    init(n, "GPT");
    let c = volume(n, Some(3000), "NTFS");
    let d = volume(n, None, "NTFS");
    file(&format!("{d}:\\neighbour.bin"), 40, 3);
    for i in 0..2 {
        file(&format!("{c}:\\filler-{i}.bin"), 800, 10 + i);
    }
    for i in 0..4 {
        file(&format!("{c}:\\keep-{i}.bin"), keep_mib / 4, 20 + i);
    }
    for i in 0..2 {
        std::fs::remove_file(format!("{c}:\\filler-{i}.bin")).unwrap();
    }
    let files = hashes(n);
    assert_eq!(files.len(), 5, "{files:?}");
    vhd.detach();
    (vhd, files)
}

fn first_letter(n: u32) -> String {
    powershell(&format!("(Get-Partition -DiskNumber {n} | Where-Object DriveLetter | Sort-Object Offset | Select-Object -First 1).DriveLetter"))
}

#[test]
fn files_at_the_far_end_are_moved_and_only_that_partitions_end_changes() {
    let Some((_lock, _tmp, dir)) = setup() else { return };
    say("ROOM 2: files at the far end, a second volume behind");
    let (vhd, files) = filled(&dir, "move.vhd", 400);
    let n = vhd.attach();
    let c = first_letter(n);
    let room = offered(n, small(), &c);
    assert_eq!(room["ok"], true, "{room}");
    let (tables, was) = (both_tables(n), part(n, &c));
    let (r, _) = make(n, small(), &request(n, &room, 2 * GB), &mut |_| {});
    r.unwrap();
    let is = part(n, &c);
    assert!(was.size - is.size >= 2 * GB, "{} -> {}", was.size, is.size);
    only_those_bytes(&tables, &both_tables(n), was.number);
    assert_eq!(hashes(n), files);
    say(format!("  files the same; {}", scan(n)));
}

#[test]
fn another_windows_that_is_asleep_stops_it() {
    let Some((_lock, _tmp, dir)) = setup() else { return };
    say("ROOM 5: a hibernated Windows on another volume");
    let (vhd, files) = filled(&dir, "asleep.vhd", 100);
    let n = vhd.attach();
    let c = first_letter(n);
    let other = powershell(&format!("(Get-Partition -DiskNumber {n} | Where-Object DriveLetter | Sort-Object Offset | Select-Object -Last 1).DriveLetter"));
    let awake = offered(n, small(), &c);
    assert_eq!(awake["ok"], true, "{awake}");
    let before = both_tables(n);
    let hiberfil = format!("{other}:\\hiberfil.sys");
    std::fs::write(&hiberfil, b"HIBR and the rest of a sleeping Windows").unwrap();
    assert_eq!(offered(n, small(), &c)["reason"], "asleep");
    let (r, _) = make(n, small(), &request(n, &awake, 2 * GB), &mut |_| {});
    assert_eq!(r.unwrap_err().code, "asleep");
    assert!(both_tables(n) == before);
    std::fs::write(&hiberfil, b"wake: it was started again").unwrap();
    assert_eq!(offered(n, small(), &c)["ok"], true);
    std::fs::remove_file(&hiberfil).unwrap();
    assert_eq!(hashes(n), files);
}

#[test]
fn refusals_leave_the_disk_as_it_was() {
    let Some((_lock, _tmp, dir)) = setup() else { return };
    say("ROOM 3: refusals on real Windows");
    let (vhd, files) = filled(&dir, "refuse.vhd", 100);
    let n = vhd.attach();
    let c = first_letter(n);
    let room = offered(n, small(), &c);
    let before = both_tables(n);
    let good = request(n, &room, 2 * GB);
    for (req, code) in [
        (Request { confirm: "yes".into(), ..good.clone() }, "room-consent"),
        (Request { backup: false, ..good.clone() }, "room-consent"),
        (Request { bytes: 3 * GB, ..good.clone() }, "room-amount"),
        (Request { bytes: 10 * MIB, ..good.clone() }, "room-amount"),
        (Request { volume: good.volume.replace('.', "-"), ..good.clone() }, "room-changed"),
    ] {
        let (r, _) = make(n, small(), &req, &mut |_| {});
        assert_eq!(r.unwrap_err().code, code);
        assert!(both_tables(n) == before, "{code}: the table changed");
    }

    say(" the partition changes after it was listed");
    powershell(&format!("$p = Get-Partition -DriveLetter {c}; Resize-Partition -InputObject $p -Size ($p.Size - 100MB)"));
    let before = both_tables(n);
    let (r, _) = make(n, small(), &good, &mut |_| {});
    assert_eq!(r.unwrap_err().code, "room-changed");

    say(" the PowerShell that resizes refuses a partition that is not the one described");
    let facts = pretend(n).unwrap();
    let mut old = facts.drives[0].parts.iter().find(|p| p.letter == c).unwrap().clone();
    old.size += 100 * MIB;
    let e = room_windows::resize(&facts.drives[0], &old, 2000 * MIB).unwrap_err();
    assert!(e.contains("not the one that was checked"), "{e}");
    assert!(both_tables(n) == before);
    assert_eq!(hashes(n), files);

    say(" MBR and ReFS");
    let mbr = Vhd::create(&dir, "mbr.vhd", 2048);
    let m = mbr.attach();
    init(m, "MBR");
    let letter = volume(m, None, "NTFS");
    assert_eq!(offered(m, small(), &letter)["reason"], "mbr");
    mbr.detach();
    let refs = Vhd::create(&dir, "refs.vhd", 8192);
    let m = refs.attach();
    init(m, "GPT");
    let letter = powershell(&format!("$p = New-Partition -DiskNumber {m} -UseMaximumSize -AssignDriveLetter; try {{ $null = $p | Format-Volume -FileSystem ReFS -Confirm:$false; (Get-Partition -DiskNumber {m} -PartitionNumber $p.PartitionNumber).DriveLetter }} catch {{ '' }}"));
    if letter.is_empty() {
        say("  NOT TESTED: this Windows can't make a ReFS volume");
    } else {
        assert_eq!(offered(m, small(), &letter)["reason"], "refs");
    }
}

#[test]
fn a_disk_pulled_in_the_middle_keeps_its_files() {
    let Some((_lock, _tmp, dir)) = setup() else { return };
    say("ROOM 4: the disk is pulled while Windows works");
    let (master, files) = filled(&dir, "master.vhd", 800);
    for (i, after) in [0u64, 700, 1500, 2500, 4000, 6000].into_iter().enumerate() {
        say(format!(" pulled {after} ms after the resize began"));
        let vhd = master.copy(&format!("pull-{i}.vhd"));
        let n = vhd.attach();
        let c = first_letter(n);
        let room = offered(n, small(), &c);
        let (before, was) = (table(n), part(n, &c));
        let began = Instant::now();
        let mut puller = None;
        let (r, _) = make(n, small(), &request(n, &room, 2 * GB), &mut |e| {
            if matches!(e, Event::Step { id: "room-shrink", .. }) {
                let (path, dir) = (vhd.path.clone(), vhd.dir.clone());
                puller = Some(std::thread::spawn(move || {
                    std::thread::sleep(Duration::from_millis(after));
                    diskpart(&dir, &format!("select vdisk file=\"{}\"\ndetach vdisk\n", path.display()));
                    Instant::now()
                }));
            }
        });
        let pulled = puller.expect("the resize never began").join().unwrap();
        say(format!("  make ended {} ms after the pull, {} ms in all", Instant::now().duration_since(pulled).as_millis(), began.elapsed().as_millis()));
        let n = vhd.attach();
        let now = table(n);
        if now == before {
            say("  the table is as it was");
            assert!(r.is_err(), "said done with nothing done");
        } else {
            let size = room::only_the_end_moved(&before, &now, &was, 512).expect("something else changed in the table");
            say(format!("  the partition is {size} bytes now"));
        }
        assert_eq!(hashes(n), files, "pulled after {after} ms");
        say(format!("  every file is the same; {}", scan(n)));
    }
}

/// What a program without administrator rights gets, which decides whether the app has to ask before it can look.
/// Printed, not asserted: `runas /trustlevel` is not quite the same as a person's own unelevated program.
#[test]
fn what_the_listing_says_without_rights() {
    let Some((_lock, _tmp, dir)) = setup() else { return };
    let out = dir.join("list.txt");
    let exe = dir.join("anathema-flash.exe");
    std::fs::copy(env!("CARGO_BIN_EXE_anathema-flash"), &exe).unwrap();
    let elevated = Command::new(&exe).args(["room", "list", "--json"]).output().unwrap();
    say(format!("elevated: {}", String::from_utf8_lossy(&elevated.stdout).trim()));
    assert!(elevated.status.success());
    let line = format!("cmd.exe /c \"{} room list --json > {} 2>&1\"", exe.display(), out.display());
    let started = Command::new(platform::system_exe("runas.exe")).arg("/trustlevel:0x20000").arg(line).status().unwrap();
    let end = Instant::now() + Duration::from_secs(120);
    let mut said = String::new();
    while Instant::now() < end && !(said.contains("\"done\"") || said.contains("\"error\"")) {
        std::thread::sleep(Duration::from_secs(1));
        said = std::fs::read_to_string(&out).unwrap_or_default();
    }
    say(format!("without rights ({started}): {said}"));
}
