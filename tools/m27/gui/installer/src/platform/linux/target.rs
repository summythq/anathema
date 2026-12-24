//! Everything that writes to the chosen drive: wiping what was on it, the partition table, the encrypted build
//! area, the finished volume and boot files. Each step checks what it is about to write to.

use super::disks::{self, part_name};
use crate::efi;
use crate::gone::{self, Gone, Holds, Left};
use crate::gpt::{self, *};
use crate::model::*;
use crate::offer;
use crate::platform::{DriveError, Note, Progress, Target};
use std::fs::{self, File, OpenOptions};
use std::io::Read;
use std::os::fd::AsRawFd;
use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};
use std::process::Command;

pub const WORK: &str = "/run/anathema/work";
/// Where the target's boot partition is mounted from the moment the drive is prepared: the log is written there as
/// the installation goes, because the build area is encrypted with a key that only lives in memory.
pub const ESP_MNT: &str = "/run/anathema/esp";
pub const LOG_DIR: &str = "anathema-install-log";
const DM_NAME: &str = "anathema-build";
/// Where the loader's folder waits on the boot partition until the drive is complete (inside `anathema`). The firmware
/// only ever looks for `\EFI\BOOT\BOOTX64.EFI`, so under this name nothing on the drive can be started.
const LOADER_PENDING: &str = "loader-pending";
const SECTOR: u64 = 512;

fn err<E: std::fmt::Display>(what: &str) -> impl Fn(E) -> String + '_ {
    move |e| format!("{what}: {e}")
}

fn run(cmd: &str, args: &[&str]) -> Result<(), String> {
    let o = Command::new(cmd).args(args).output().map_err(|e| format!("{cmd}: {e}"))?;
    if o.status.success() {
        Ok(())
    } else {
        Err(format!("{cmd} {}: {}", args.join(" "), String::from_utf8_lossy(&o.stderr).trim()))
    }
}

fn random(n: usize) -> Result<Vec<u8>, String> {
    let mut b = vec![0u8; n];
    File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut b)).map_err(err("/dev/urandom"))?;
    Ok(b)
}

// ---- GPT -------------------------------------------------------------------------------------------------

/// Where the three partitions go: boot, macOS, and the build area in what is left of `first..=end` (sectors).
/// All on 1 MiB boundaries.
pub fn layout_in(first: u64, end: u64, layout: &Layout, unique: [[u8; 16]; 3], final_types: bool) -> Vec<GptPart> {
    let mib = MIB / SECTOR;
    let esp_first = first.div_ceil(mib) * mib;
    let esp_last = esp_first + layout.esp / SECTOR - 1;
    let mac_first = (esp_last + 1).div_ceil(mib) * mib;
    let mac_last = mac_first + layout.macos / SECTOR - 1;
    let work_first = (mac_last + 1).div_ceil(mib) * mib;
    let work_last = (end + 1) / mib * mib - 1;
    // until the installation is verified nothing on the disk claims to be bootable
    let mut v = vec![
        GptPart { kind: if final_types { ESP_GUID } else { LINUX_GUID }, unique: unique[0], first: esp_first, last: esp_last, name: NAME_ESP },
        GptPart { kind: if final_types { APFS_GUID } else { LINUX_GUID }, unique: unique[1], first: mac_first, last: mac_last, name: NAME_MACOS },
    ];
    if !final_types {
        v.push(GptPart { kind: LUKS_GUID, unique: unique[2], first: work_first, last: work_last, name: NAME_BUILD });
    }
    v
}

/// The same for a whole drive of `sectors`: from the first megabyte to the last one before the backup table.
pub fn layout_parts(sectors: u64, layout: &Layout, unique: [[u8; 16]; 3], final_types: bool) -> Vec<GptPart> {
    layout_in(MIB / SECTOR, sectors - 34, layout, unique, final_types)
}

fn reread(f: &File) {
    const BLKRRPART: libc::c_ulong = 0x125F;
    // the kernel may need a moment to let go of the old partitions (an image in a test has none)
    for _ in 0..if cfg!(test) { 1 } else { 20 } {
        if unsafe { libc::ioctl(f.as_raw_fd(), BLKRRPART as libc::Ioctl) } == 0 {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(if cfg!(test) { 0 } else { 250 }));
    }
}

fn wait_for(path: &Path) -> Result<(), String> {
    for _ in 0..if cfg!(test) { 1 } else { 100 } {
        if path.exists() {
            return Ok(());
        }
        std::thread::sleep(std::time::Duration::from_millis(if cfg!(test) { 0 } else { 100 }));
    }
    Err(format!("{} did not appear", path.display()))
}

/// Every byte that this file writes to a drive goes through here, so that a test can cut the power after any of them.
fn put(dev: &File, bytes: &[u8], at: u64) -> std::io::Result<()> {
    #[cfg(test)]
    tests::journal(|j| j.push(tests::Op::Write(at, bytes.to_vec())));
    dev.write_all_at(bytes, at)
}

/// What was written before this is on the drive before anything that is written after it.
fn flush(dev: &File) -> Result<(), String> {
    #[cfg(test)]
    tests::journal(|j| j.push(tests::Op::Flush));
    dev.sync_all().map_err(err("flushing"))
}

fn write_gpt(dev: &File, sectors: u64, parts: &[GptPart], disk_guid: [u8; 16]) -> Result<(), String> {
    let (front, back) = gpt(sectors, disk_guid, parts);
    // a whole drive that was just erased: sector 0 is ours to write, and the protective MBR in it is what makes the
    // kernel read the table at all (a table without it shows no partitions). A drive that keeps other systems never
    // comes through here: `write_table` leaves its sector 0 alone.
    put(dev, &front, 0).map_err(err("writing the partition table"))?;
    put(dev, &back, (sectors - 33) * SECTOR).map_err(err("writing the backup partition table"))?;
    flush(dev)?;
    reread(dev);
    Ok(())
}

// ---- the encrypted build area: dm-crypt through the device mapper's own ioctls --------------------------------

#[repr(C)]
struct DmIoctl {
    version: [u32; 3],
    data_size: u32,
    data_start: u32,
    target_count: u32,
    open_count: i32,
    flags: u32,
    event_nr: u32,
    padding: u32,
    dev: u64,
    name: [u8; 128],
    uuid: [u8; 129],
    data: [u8; 7],
}

const DM_DEV_CREATE: libc::c_ulong = 0xC138_FD03;
const DM_DEV_REMOVE: libc::c_ulong = 0xC138_FD04;
const DM_DEV_SUSPEND: libc::c_ulong = 0xC138_FD06;
const DM_TABLE_LOAD: libc::c_ulong = 0xC138_FD09;

fn dm(cmd: libc::c_ulong, name: &str, table: Option<(u64, &str, &str)>) -> Result<u64, String> {
    assert_eq!(std::mem::size_of::<DmIoctl>(), 312);
    let ctl = OpenOptions::new().read(true).write(true).open("/dev/mapper/control").map_err(err("/dev/mapper/control"))?;
    let mut buf = vec![0u8; 312 + 4096];
    let (head, rest) = buf.split_at_mut(312);
    let io = unsafe { &mut *(head.as_mut_ptr() as *mut DmIoctl) };
    io.version = [4, 0, 0];
    io.data_size = (312 + 4096) as u32;
    io.data_start = 312;
    io.name[..name.len()].copy_from_slice(name.as_bytes());
    if let Some((sectors, target, params)) = table {
        io.target_count = 1;
        // dm_target_spec: start, length, status, next, type[16], then the parameters
        rest[0..8].copy_from_slice(&0u64.to_le_bytes());
        rest[8..16].copy_from_slice(&sectors.to_le_bytes());
        rest[24..24 + target.len()].copy_from_slice(target.as_bytes());
        rest[40..40 + params.len()].copy_from_slice(params.as_bytes());
        let next = (40 + params.len() + 1).div_ceil(8) * 8;
        rest[20..24].copy_from_slice(&(next as u32).to_le_bytes());
    }
    let r = unsafe { libc::ioctl(ctl.as_raw_fd(), cmd as libc::Ioctl, buf.as_mut_ptr()) };
    // the key was in that buffer
    let dev = unsafe { &*(buf.as_ptr() as *const DmIoctl) }.dev;
    buf.iter_mut().for_each(|b| *b = 0);
    if r != 0 {
        return Err(format!("device mapper: {}", std::io::Error::last_os_error()));
    }
    Ok(dev)
}

/// Opens `part` as an encrypted device with a key that exists nowhere else, and returns the device to use. The mapping is
/// made from the open partition's device number, not from a name that another drive could have by now.
fn crypt_open(part: &File, key: &[u8]) -> Result<PathBuf, String> {
    let st = part.metadata().map_err(err("the build partition"))?;
    use std::os::unix::fs::MetadataExt;
    let (major, minor) = (libc::major(st.rdev()), libc::minor(st.rdev()));
    let sectors = blk_size(part)? / SECTOR;
    let hex: String = key.iter().map(|b| format!("{b:02x}")).collect();
    let params = format!("aes-xts-plain64 {hex} 0 {major}:{minor} 0 1 allow_discards");
    let _ = dm(DM_DEV_REMOVE, DM_NAME, None);
    dm(DM_DEV_CREATE, DM_NAME, None)?;
    let r = dm(DM_TABLE_LOAD, DM_NAME, Some((sectors, "crypt", &params))).and_then(|_| dm(DM_DEV_SUSPEND, DM_NAME, None));
    match r {
        Ok(dev) => {
            // the device number as the kernel encodes it for user space: minor in the low 8 bits and from bit 20
            let minor = (dev & 0xff) | ((dev >> 12) & 0xfff00);
            let p = PathBuf::from(format!("/dev/dm-{minor}"));
            wait_for(&p)?;
            Ok(p)
        }
        Err(e) => {
            let _ = dm(DM_DEV_REMOVE, DM_NAME, None);
            Err(e)
        }
    }
}

fn blk_size(f: &File) -> Result<u64, String> {
    const BLKGETSIZE64: libc::c_ulong = 0x8008_1272;
    let mut n = 0u64;
    if unsafe { libc::ioctl(f.as_raw_fd(), BLKGETSIZE64 as libc::Ioctl, &mut n) } != 0 {
        return Err(format!("reading a device's size: {}", std::io::Error::last_os_error()));
    }
    Ok(n)
}

fn zero(dev: &File, off: u64, len: u64) -> Result<(), String> {
    let block = vec![0u8; MIB as usize];
    let mut done = 0;
    while done < len {
        let n = (len - done).min(MIB) as usize;
        put(dev, &block[..n], off + done).map_err(err("erasing"))?;
        done += n as u64;
    }
    Ok(())
}

// ---- is it still the drive that was chosen ------------------------------------------------------------------

/// How the steps below reach a drive. A name such as `sda` can belong to another drive a moment after it was looked at,
/// so what counts is what the kernel says about the drive that is OPEN. A trait, so a test can swap drives in between.
trait Drives {
    fn list(&self) -> Vec<Disk>;
    fn open(&self, path: &Path, how: &OpenOptions) -> std::io::Result<File>;
    /// The kernel's number for this drive since it was plugged in (`diskseq`); never used twice. For an open partition,
    /// that of its drive.
    fn generation(&self, dev: &File) -> Result<String, String>;
    fn size(&self, dev: &File) -> Result<u64, String>;
    fn serial(&self, dev: &File, generation: &str) -> Result<String, String>;
}

struct ThisPc;
impl Drives for ThisPc {
    fn list(&self) -> Vec<Disk> {
        disks::list()
    }
    fn open(&self, path: &Path, how: &OpenOptions) -> std::io::Result<File> {
        how.open(path)
    }
    fn generation(&self, dev: &File) -> Result<String, String> {
        const BLKGETDISKSEQ: libc::c_ulong = 0x8008_1280;
        let mut n = 0u64;
        if unsafe { libc::ioctl(dev.as_raw_fd(), BLKGETDISKSEQ as libc::Ioctl, &mut n) } != 0 {
            return Err(format!("asking which drive this is: {}", std::io::Error::last_os_error()));
        }
        Ok(n.to_string())
    }
    fn size(&self, dev: &File) -> Result<u64, String> {
        blk_size(dev)
    }
    fn serial(&self, dev: &File, generation: &str) -> Result<String, String> {
        use std::os::unix::fs::MetadataExt;
        let n = dev.metadata().map_err(err("the drive"))?.rdev();
        disks::serial_of_device(libc::major(n), libc::minor(n), generation)
    }
}

/// Opens the drive for writing and makes sure that what is open is the drive that was chosen. Nothing may be written
/// through a handle that did not come from here.
fn open_drive(drives: &dyn Drives, disk: &Disk, how: &OpenOptions) -> Result<File, String> {
    let path = format!("/dev/{}", disk.id);
    let dev = drives.open(Path::new(&path), how).map_err(err(&path))?;
    let generation = drives.generation(&dev)?;
    let (size, serial) = (drives.size(&dev)?, drives.serial(&dev, &generation)?);
    if generation != disk.generation || size != disk.size || serial != disk.serial {
        return Err(format!("{path} is not the drive that was chosen any more. Nothing was written to the drive that has this name now"));
    }
    Ok(dev)
}

/// Opens a partition and makes sure that it is on the chosen drive. For a tool that needs a path: call this directly
/// before and keep the file open meanwhile, because the kernel does not give an open drive's name to another one.
fn open_partition(drives: &dyn Drives, path: &Path, disk: &Disk, how: &OpenOptions) -> Result<File, String> {
    let part = drives.open(path, how).map_err(|e| format!("{}: {e}", path.display()))?;
    if drives.generation(&part)? != disk.generation {
        return Err(format!("{} is not on the drive that was chosen any more. Nothing was written to the drive it is on now", path.display()));
    }
    Ok(part)
}

/// Where the core may write the macOS volume.
pub fn volume_target(target: &Target) -> Result<PathBuf, String> {
    open_partition(&ThisPc, &target.macos_dev, &target.disk, OpenOptions::new().read(true))?;
    Ok(target.macos_dev.clone())
}

// ---- the steps ---------------------------------------------------------------------------------------------

fn write_table(dev: &File, t: &Table) -> Result<(), String> {
    let (front, back) = t.write_bytes();
    // sector 0 is never written: it holds another system's boot code on a drive that has one
    // the front copy first and flushed before the back one: a cut between them leaves two valid copies that differ
    // only in our own entries and those that made way for them, which `read_table_repairing` mends
    put(dev, &front[512..], 512).map_err(err("writing the partition table"))?;
    flush(dev)?;
    put(dev, &back, (t.sectors - 33) * SECTOR).map_err(err("writing the backup partition table"))?;
    flush(dev)?;
    reread(dev);
    Ok(())
}

/// `read_table` after a write, from the drive itself and not from what the kernel still has in memory of it.
fn read_back(dev: &File, sectors: u64) -> Result<Table, String> {
    for (at, len) in [(0, 34 * SECTOR), ((sectors - 33) * SECTOR, 33 * SECTOR)] {
        unsafe { libc::posix_fadvise(dev.as_raw_fd(), at as libc::off_t, len as libc::off_t, libc::POSIX_FADV_DONTNEED) };
    }
    read_table(dev, sectors)
}

/// What the ends of the partitions that stay hold: a checksum of the first and the last MiB of each, read from the drive.
/// Taken before the first write and compared after the table is written. None where one can't be read: that is no reason
/// to stop, as long as it stays so.
fn edges(dev: &File, stays: &[&Part]) -> Vec<Option<u32>> {
    let sum = |at: u64, len: u64| {
        let mut b = vec![0u8; len as usize];
        unsafe { libc::posix_fadvise(dev.as_raw_fd(), at as libc::off_t, len as libc::off_t, libc::POSIX_FADV_DONTNEED) };
        dev.read_exact_at(&mut b, at).ok().map(|_| crc32(&b))
    };
    stays.iter().flat_map(|p| {
        let n = p.size.min(MIB);
        [sum(p.start, n), sum(p.start + p.size - n, n)]
    }).collect()
}

/// The first sector of a partition that is being deleted, from before the first of its bytes goes until the table no longer
/// has it. A PC that loses power in between still lists the partition, and this says why nothing is in it. It names the
/// entry it is for, so that it means nothing anywhere else.
fn marker(unique: &[u8; 16], first: u64, last: u64) -> [u8; 512] {
    let mut b = [0u8; 512];
    b[..24].copy_from_slice(b"ANATHEMA WAS MAKING ROOM");
    b[32..48].copy_from_slice(unique);
    b[48..56].copy_from_slice(&first.to_le_bytes());
    b[56..64].copy_from_slice(&last.to_le_bytes());
    b
}

/// Whether an installation was cut off while it was deleting this partition.
pub fn given_up(f: &File, unique: &[u8; 16], first: u64, last: u64) -> bool {
    let mut b = [0u8; 512];
    f.read_exact_at(&mut b, first * SECTOR).is_ok() && b == marker(unique, first, last)
}

/// The same for a whole drive that is being erased: in the last sector of the first MiB, which nothing of ours uses. It names
/// the drive's size, so that a copy on another drive means nothing.
const ERASING_AT: u64 = MIB - SECTOR;

fn erasing_marker(size: u64) -> [u8; 512] {
    let mut b = [0u8; 512];
    b[..24].copy_from_slice(b"ANATHEMA WAS ERASING ALL");
    b[32..40].copy_from_slice(&size.to_le_bytes());
    b
}

/// Whether an installation was cut off while it was erasing this drive.
pub fn was_erasing(f: &File, size: u64) -> bool {
    let mut b = [0u8; 512];
    f.read_exact_at(&mut b, ERASING_AT).is_ok() && b == erasing_marker(size)
}

/// Zeros, but for the marker of the drive.
fn zero_around_marker(dev: &File, off: u64, len: u64) -> Result<(), String> {
    let (end, after) = (off + len, ERASING_AT + SECTOR);
    if end <= ERASING_AT || off >= after {
        return zero(dev, off, len);
    }
    zero(dev, off, ERASING_AT.saturating_sub(off))?;
    zero(dev, after.max(off), end.saturating_sub(after.max(off)))
}

fn read_table(dev: &File, sectors: u64) -> Result<Table, String> {
    let mut front = vec![0u8; 34 * 512];
    let mut back = vec![0u8; 33 * 512];
    dev.read_exact_at(&mut front, 0).map_err(err("reading the partition table"))?;
    dev.read_exact_at(&mut back, (sectors - 33) * SECTOR).map_err(err("reading the backup partition table"))?;
    Table::parse(&front, &back, sectors).map_err(|e| format!("the partition table cannot be used: {e}"))
}

/// `read_table`, and when a cut between the two writes of a change of ours left the copies different (only in our own
/// entries), the back copy is made to match the front one first. Used where a drive may hold an unfinished install.
/// Also says whether it did that, which is a write.
fn read_table_repairing(dev: &File, sectors: u64) -> Result<(Table, bool), DriveError> {
    match read_table(dev, sectors) {
        Ok(t) => Ok((t, false)),
        Err(first) => {
            let mut front = vec![0u8; 34 * 512];
            let mut back = vec![0u8; 33 * 512];
            dev.read_exact_at(&mut front, 0).map_err(err("reading the partition table")).map_err(DriveError::nothing_written)?;
            dev.read_exact_at(&mut back, (sectors - 33) * SECTOR).map_err(err("reading the backup partition table")).map_err(DriveError::nothing_written)?;
            match Table::parse_repairable(&front, &back, sectors) {
                Ok(t) => {
                    write_table(dev, &t)?;
                    Ok((read_back(dev, sectors)?, true))
                }
                Err(_) => Err(DriveError::nothing_written(first)),
            }
        }
    }
}

/// Where the first piece with anything but zeros is in this range of the drive; every byte is read. `progress` is told how
/// far it is, and says false when it is to stop.
fn first_byte(dev: &File, start: u64, size: u64, progress: Progress) -> Result<Option<u64>, String> {
    let mut b = vec![0u8; 4 * MIB as usize];
    let mut done = 0;
    while done < size {
        if !progress(done, size) {
            return Err("it was stopped".into());
        }
        let n = (size - done).min(4 * MIB) as usize;
        dev.read_exact_at(&mut b[..n], start + done).map_err(err("reading a partition"))?;
        if b[..n].iter().any(|&x| x != 0) {
            return Ok(Some(start + done));
        }
        // what was read is not needed again: a hundred gigabytes of zeros would push everything else out of memory
        unsafe { libc::posix_fadvise(dev.as_raw_fd(), (start + done) as i64, n as i64, libc::POSIX_FADV_DONTNEED) };
        done += n as u64;
    }
    progress(size, size);
    Ok(None)
}

/// Whether the kernel has this partition begin at this sector.
fn starts_at(node: &str, first: u64) -> bool {
    fs::read_to_string(format!("/sys/class/block/{node}/start")).is_ok_and(|s| s.trim().parse() == Ok(first))
}

fn dev_of(disk: &str, n: u32) -> PathBuf {
    PathBuf::from(format!("/dev/{}", part_name(disk, n)))
}

/// Checks the drive is still the one that was chosen, lays out the three partitions (wiping the drive, or only adding
/// them beside what is there) and mounts the encrypted build area.
pub fn prepare(disk: &Disk, layout: Layout, place: &Place, progress: Progress, note: Note) -> Result<Target, DriveError> {
    // looked at while what goes is still there to be read; nothing is written by looking
    let gone = gone_of(disk, place);
    let dead = scan(disk, place, &gone).1;
    let installs = old_installations(disk, place);
    let target = prepare_on(&ThisPc, disk, layout, place, progress, note)?;
    for l in &dead {
        note(&format!("{} starts nothing now that its system is deleted: it is left out of the start menu and the boot list (its files stay)", l.path));
    }
    forget_dead(&dead, &gone, &installs, note);
    REMOVED_FIRST.store(!dead.is_empty(), std::sync::atomic::Ordering::Relaxed);
    *GONE.lock().unwrap() = Some((target.unique[0], gone));
    Ok(target)
}

/// The last look before the first write, and the drive opened for writing. Nothing is written here.
fn open_chosen(drives: &dyn Drives, disk: &Disk, place: &Place) -> Result<(Disk, File), String> {
    let now = drives.list();
    let cur = now.into_iter().find(|d| d.id == disk.id).ok_or("the drive is no longer there")?;
    if !cur.same_as(disk) {
        return Err("the drive is not the one that was chosen (serial, size or model changed)".into());
    }
    let refusal = match place {
        Place::Whole => cur.refusal.clone(),
        Place::Beside(_) | Place::Instead(_) => cur.beside_refusal(),
    };
    if let Some(r) = refusal {
        return Err(format!("the drive may not be used for this: {r:?}"));
    }
    if place.region().is_some() && !offer::unchanged(&cur, disk) {
        return Err("what is on the drive changed since the plan was made".into());
    }
    if !offer::offered(&cur, place) {
        return Err("the place that was chosen is not there any more".into());
    }
    let dev = open_drive(drives, disk, OpenOptions::new().read(true).write(true).custom_flags_excl())?;
    // from here on nothing else can change the drive: the table once more, byte for byte, through the handle that writes
    if place.region().is_some() && disks::table_id(&dev, disk.size) != Some(disk.table_id) {
        return Err("the partition table changed since the plan was made".into());
    }
    Ok((cur, dev))
}

/// The only stretches of the drive that installing in `region` may write to besides the two copies of the table: the
/// place itself, and the sections that go (one that doesn't start on a whole MiB begins a little before the place).
fn ours_to_write(cur: &Disk, region: &Region) -> Vec<(u64, u64)> {
    std::iter::once((region.start, region.start + region.size)).chain(cur.gone(region).iter().map(|p| (p.start, p.start + p.size))).collect()
}

/// Wipes what identifies old contents in the sections that go and where the new partitions begin and end, so that nothing
/// is found again in the new layout. The first sector of each section that goes gets its `marker` before that, which
/// `clear_markers` takes away once the table is written. Every range is checked against `ours_to_write` before the first of them is written.
fn wipe_place(dev: &File, cur: &Disk, region: &Region, parts: &[GptPart], goes: &[gpt::Entry]) -> Result<(), DriveError> {
    let may = ours_to_write(cur, region);
    let gone = cur.gone(region).into_iter().map(|p| (p.start, p.size));
    let new = parts.iter().map(|p| (p.first * SECTOR, (p.last + 1 - p.first) * SECTOR));
    let mut ranges = vec![];
    for (start, size) in gone.chain(new) {
        ranges.push((start, size.min(4 * MIB)));
        if size > 68 * MIB {
            ranges.push((start + 64 * MIB, MIB)); // Btrfs keeps a second superblock here
        }
        if size > 8 * MIB {
            ranges.push((start + size - MIB, MIB));
        }
    }
    let stays = cur.kept(region);
    if !ranges.iter().all(|(at, n)| may.iter().any(|(from, to)| at >= from && at + n <= *to) && !stays.iter().any(|p| *at < p.start + p.size && p.start < at + n)) {
        return Err(DriveError::nothing_written("wiping the place would touch something that stays, so nothing was written"));
    }
    let marks: Vec<u64> = goes.iter().map(|e| e.first * SECTOR).collect();
    for e in goes {
        put(dev, &marker(&e.unique, e.first, e.last), e.first * SECTOR).map_err(err("marking what is deleted"))?;
    }
    flush(dev)?;
    for (at, n) in ranges {
        // around the markers
        let mut from = at;
        let mut inside: Vec<u64> = marks.iter().copied().filter(|m| *m >= at && *m < at + n).collect();
        inside.sort_unstable();
        for m in inside {
            zero(dev, from, m - from)?;
            from = m + SECTOR;
        }
        zero(dev, from, at + n - from)?;
    }
    flush(dev)?;
    Ok(())
}

/// The table no longer has the sections that went: their markers have done their work.
fn clear_markers(dev: &File, goes: &[gpt::Entry]) -> Result<(), String> {
    for e in goes {
        zero(dev, e.first * SECTOR, SECTOR)?;
    }
    flush(dev)
}

fn prepare_on(drives: &dyn Drives, disk: &Disk, layout: Layout, place: &Place, progress: Progress, note: Note) -> Result<Target, DriveError> {
    let (cur, dev) = open_chosen(drives, disk, place).map_err(DriveError::nothing_written)?;
    let size = disk.size;
    let r = random(64).map_err(DriveError::nothing_written)?;
    let unique: [[u8; 16]; 3] = [r[0..16].try_into().unwrap(), r[16..32].try_into().unwrap(), r[32..48].try_into().unwrap()];
    let numbers = match place {
        Place::Whole => {
            // a drive with data is allowed after the confirmation: what identifies its old contents goes first, so no
            // stale file system or table is ever found again in the new layout
            note(&format!("erasing the partition table and signatures of {} partitions", cur.parts.len()));
            // an installation of ours that goes with the drive's old contents takes its firmware entry with it
            let old = partitions_in(&dev, size / SECTOR);
            // until the new table is there, the drive says itself why nothing on it can be used
            put(&dev, &erasing_marker(size), ERASING_AT).map_err(err("marking the drive"))?;
            flush(&dev)?;
            for p in &cur.parts {
                zero_around_marker(&dev, p.start, p.size.min(4 * MIB))?;
                if p.size > 68 * MIB {
                    zero_around_marker(&dev, p.start + 64 * MIB, MIB)?; // Btrfs keeps a second superblock here
                }
                if p.size > 8 * MIB {
                    zero_around_marker(&dev, p.start + p.size - MIB, MIB)?;
                }
            }
            zero_around_marker(&dev, 0, 4 * MIB)?;
            zero(&dev, size - 4 * MIB, 4 * MIB)?;
            flush(&dev)?;
            forget_entries(&old, note);
            note("creating the partitions");
            let parts = layout_parts(size / SECTOR, &layout, unique, false);
            write_gpt(&dev, size / SECTOR, &parts, r[48..64].try_into().unwrap())?;
            zero(&dev, ERASING_AT, SECTOR)?;
            flush(&dev)?;
            [1, 2, 3]
        }
        Place::Beside(region) | Place::Instead(region) => {
            let gone = cur.gone(region);
            for p in &gone {
                note(&format!("partition {} goes: {} \"{}\", {}, {} at byte {}", p.number, p.kind, p.name, if p.fs.is_empty() { "nothing recognised in it" } else { &p.fs }, human_size(p.size), p.start));
            }
            note(&format!("making three partitions in {} at byte {}; {} existing ones are not touched", human_size(region.size), region.start, cur.parts.len() - gone.len()));
            let (before, mended) = read_table_repairing(&dev, size / SECTOR)?;
            // up to the new table nothing is written but that repair
            let refused = |text: String| DriveError { text, written: mended };
            let (mut t, mut goes) = (before.clone(), vec![]);
            for p in &gone {
                // judged by the table itself once more, not by the list the plan was made from
                let e = before.used().into_iter().find(|e| e.number == p.number).ok_or_else(|| refused("a partition that was to go is not there any more".into()))?;
                if e.first * SECTOR != p.start || (e.last + 1 - e.first) * SECTOR != p.size || !e.may_replace() {
                    return Err(refused("a partition that was to go is not what it was, or one that must stay".into()));
                }
                // One that was offered because it looked empty has to be empty: every byte of it, while nothing else can
                // write to the drive. The person was told that nothing goes.
                if matches!(place, Place::Beside(_)) {
                    note(&format!("reading all of partition {} to make sure that it is empty", p.number));
                    if let Some(at) = first_byte(&dev, p.start, p.size, progress).map_err(refused)? {
                        return Err(refused(format!("the partition that looked empty is not: there is something {} into it. It was left as it is. It can still be deleted by name, under \u{201c}Choose partitions\u{201d}", human_size(at - p.start))));
                    }
                }
                t.remove(p.number);
                goes.push(e);
            }
            let replaced = region.gone.clone();
            let first = region.start / SECTOR;
            let parts = layout_in(first, first + region.size / SECTOR - 1, &layout, unique, false);
            let mut nums = [0u32; 3];
            for (i, p) in parts.iter().enumerate() {
                nums[i] = t.add(p).map_err(refused)?;
            }
            // nothing is written unless every old entry is still there, byte for byte
            if !gpt::others_unchanged(&before, &t, &replaced, &nums) {
                return Err(refused("the new table would change an existing partition, so it was not written".into()));
            }
            // Wiped before the table is written, not after: whenever the power goes, the drive has either its old table
            // still, or the new one with three partitions that nothing old is found in, which "Start over" knows.
            let stays = cur.kept(region);
            let ends = edges(&dev, &stays);
            wipe_place(&dev, &cur, region, &parts, &goes).map_err(|e| DriveError { written: e.written || mended, ..e })?;
            write_table(&dev, &t)?;
            // read back what the drive holds: the old entries must be untouched
            let after = read_back(&dev, size / SECTOR)?;
            if !gpt::others_unchanged(&before, &after, &replaced, &nums) || nums.iter().any(|n| after.raw_entry(*n) != t.raw_entry(*n)) {
                return Err("an existing partition changed while the new ones were added. Stopping".into());
            }
            if edges(&dev, &stays) != ends {
                return Err("what is in a partition that stays changed while the new ones were added. Stopping".into());
            }
            clear_markers(&dev, &goes)?;
            nums
        }
    };
    let parts = match place {
        Place::Whole => layout_parts(size / SECTOR, &layout, unique, false),
        Place::Beside(region) | Place::Instead(region) => layout_in(region.start / SECTOR, region.start / SECTOR + region.size / SECTOR - 1, &layout, unique, false),
    };
    for (n, p) in numbers.iter().zip(&parts) {
        let node = dev_of(&disk.id, *n);
        wait_for(&node)?;
        let f = open_partition(drives, &node, disk, OpenOptions::new().read(true))?;
        let want = (p.last - p.first + 1) * SECTOR;
        // a kernel that still has the old table in mind calls something else by this name
        if blk_size(&f)? != want || !starts_at(&part_name(&disk.id, *n), p.first) {
            return Err(format!("{} is not the partition that was made", node.display()).into());
        }
    }

    // the drive is let go of here: the kernel cannot claim a partition for the encrypted mapping while the whole
    // drive is held exclusively
    drop(dev);
    note("opening the encrypted build area");
    let key = random(64)?;
    let build = open_partition(drives, &dev_of(&disk.id, numbers[2]), disk, OpenOptions::new().read(true))?;
    let mapped = crypt_open(&build, &key)?;
    drop(build);
    run("mke2fs", &["-q", "-t", "ext4", "-m", "0", "-E", "nodiscard,lazy_itable_init=1,lazy_journal_init=1", "-F", &mapped.display().to_string()])?;
    fs::create_dir_all(WORK).map_err(err(WORK))?;
    // with discard: what the build deletes is given back to the drive (and, in a test VM, to the host)
    run("mount", &["-t", "ext4", "-o", "noatime,nodev,nosuid,discard", &mapped.display().to_string(), WORK])?;
    for d in ["cache", "out", "tmp"] {
        fs::create_dir_all(Path::new(WORK).join(d)).map_err(err("the build area"))?;
    }
    // The boot partition is made now, not at the end: it is the one place on this drive that can be read without a
    // key, and the installer's log goes there while it works. Written through at once (flush), so a PC that goes
    // off without warning leaves the log up to its last seconds.
    note("making the boot partition (the log of this installation is kept on it)");
    let esp = dev_of(&disk.id, numbers[0]).display().to_string();
    let held = open_partition(drives, Path::new(&esp), disk, OpenOptions::new().read(true))?;
    run("mkfs.vfat", &["-n", "EFI", &esp])?;
    fs::create_dir_all(ESP_MNT).map_err(err(ESP_MNT))?;
    run("mount", &["-t", "vfat", "-o", "nodev,nosuid,noexec,flush", &esp, ESP_MNT])?;
    drop(held);
    fs::create_dir_all(Path::new(ESP_MNT).join(LOG_DIR)).map_err(err("the log folder"))?;
    Ok(Target { disk: disk.clone(), layout, work: WORK.into(), esp_dev: dev_of(&disk.id, numbers[0]), macos_dev: dev_of(&disk.id, numbers[1]), place: place.clone(), numbers, unique })
}

/// Gives up the build area of an installation that was stopped: its mounts, and its key. Safe to call when there is
/// nothing to release.
pub fn release_build_area() {
    let mounted = |p: &str| fs::read_to_string("/proc/mounts").unwrap_or_default().lines().any(|l| l.split(' ').nth(1) == Some(p));
    if mounted(ESP_MNT) {
        let _ = run("umount", &[ESP_MNT]).or_else(|_| run("umount", &["-l", ESP_MNT]));
    }
    if mounted(WORK) {
        let _ = run("umount", &[WORK]).or_else(|_| run("umount", &["-l", WORK]));
    }
    let _ = dm(DM_DEV_REMOVE, DM_NAME, None);
}

/// True when the encrypted build area that is open right now lives on a partition of this drive.
fn build_area_is_on(disk: &str) -> bool {
    let Ok(dir) = fs::read_dir("/sys/block") else { return false };
    dir.flatten().filter(|e| e.file_name().to_string_lossy().starts_with("dm-")).any(|e| {
        let base = e.path();
        fs::read_to_string(base.join("dm/name")).is_ok_and(|n| n.trim() == DM_NAME)
            && fs::read_dir(base.join("slaves")).is_ok_and(|d| d.flatten().any(|s| slave_is_on(&s.file_name().to_string_lossy(), disk)))
    })
}

/// `nvme0n1p3` and `sda3` are on `nvme0n1` and `sda`, but `sdaa3` is not on `sda`.
fn slave_is_on(slave: &str, disk: &str) -> bool {
    slave.strip_prefix(disk).is_some_and(|r| {
        let r = r.strip_prefix('p').unwrap_or(r);
        !r.is_empty() && r.chars().all(|c| c.is_ascii_digit())
    })
}

/// Menu 9 of the text installer: erase a drive that holds nothing but an unfinished installation of ours. It is looked at
/// again right before anything is written, and anything that is not exactly that is refused.
pub fn erase_unfinished(disk: &Disk, note: Note) -> Result<(), DriveError> {
    erase_unfinished_on(&ThisPc, disk, note)
}

/// Looks at a drive with an unfinished installation again and opens it for writing. Nothing is written here.
fn open_unfinished(drives: &dyn Drives, disk: &Disk) -> Result<(Disk, File), String> {
    // Looked at first with the build area as it is: only a drive that really is an unfinished installation of ours has
    // it let go of, so a refusal here leaves a failed installation able to retry.
    {
        let first = drives.list();
        let cur = first.iter().find(|d| d.id == disk.id).ok_or("the drive is no longer there")?;
        if !cur.same_as(disk) || !matches!(cur.refusal, None | Some(crate::model::Refusal::InUse)) || !(cur.is_unfinished() || cur.unfinished_parts().is_some()) {
            return Err("the drive no longer holds an unfinished installation. Nothing was changed".into());
        }
    }
    // only the build area of THIS drive is let go of: a failed installation on another drive keeps its own
    if build_area_is_on(&disk.id) {
        release_build_area();
    }
    let now = drives.list();
    let cur = now.into_iter().find(|d| d.id == disk.id).ok_or("the drive is no longer there")?;
    if !cur.same_as(disk) {
        return Err("the drive is not the one that was chosen (serial, size or model changed)".into());
    }
    if let Some(r) = &cur.refusal {
        return Err(format!("the drive may not be used: {r:?}"));
    }
    if !cur.is_unfinished() && cur.unfinished_parts().is_none() {
        return Err("the drive no longer holds an unfinished installation".into());
    }
    let dev = open_drive(drives, disk, OpenOptions::new().read(true).write(true).custom_flags_excl())?;
    Ok((cur, dev))
}

fn erase_unfinished_on(drives: &dyn Drives, disk: &Disk, note: Note) -> Result<(), DriveError> {
    let (cur, dev) = open_unfinished(drives, disk).map_err(DriveError::nothing_written)?;
    let size = disk.size;
    if !cur.is_unfinished() {
        // stopped beside other things: only our own three entries go, the rest of the table is written back as it was
        let triple = cur.unfinished_parts().ok_or_else(|| DriveError::nothing_written("the drive no longer holds an unfinished installation"))?;
        let (before, mended) = read_table_repairing(&dev, size / SECTOR)?;
        // up to the erasing nothing is written but that repair
        let refused = |text: &str| DriveError { text: text.into(), written: mended };
        let mut t = before.clone();
        let (mut gone, mut gone_ids) = (vec![], vec![]);
        for &i in &triple {
            let p = &cur.parts[i];
            let e = before.used().into_iter().find(|e| e.number == p.number).ok_or_else(|| refused("one of our partitions is not in the table any more"))?;
            if e.first * SECTOR != p.start || (e.last + 1 - e.first) * SECTOR != p.size || !(e.name == p.name) {
                return Err(refused("a partition is not what it was a moment ago, so nothing was erased"));
            }
            gone.push((e.number, p.start, p.size));
            gone_ids.push(e.unique);
        }
        // the new table is made and judged before anything is erased
        let numbers: Vec<u32> = gone.iter().map(|g| g.0).collect();
        for n in &numbers {
            t.remove(*n);
        }
        if !gpt::others_unchanged(&before, &t, &numbers, &[]) {
            return Err(refused("removing them would change another partition, so nothing was erased"));
        }
        note(&format!("removing the unfinished installation on {} ({} partitions); the other {} are not touched", disk.model, triple.len(), cur.parts.len() - triple.len()));
        for (_, start, len) in &gone {
            zero(&dev, *start, (*len).min(4 * MIB))?;
            if *len > 8 * MIB {
                zero(&dev, start + len - MIB, MIB)?;
            }
        }
        flush(&dev)?;
        write_table(&dev, &t)?;
        let after = read_back(&dev, size / SECTOR)?;
        if !gpt::others_unchanged(&before, &after, &numbers, &[]) || after.used().len() + numbers.len() != before.used().len() {
            return Err("another partition changed while ours were removed. Stopping".into());
        }
        reread(&dev);
        unsafe { libc::sync() };
        forget_entries(&gone_ids, note);
        note("the unfinished installation is gone; the room is free again");
        return Ok(());
    }
    note(&format!("erasing the unfinished installation on {} ({} partitions)", disk.model, cur.parts.len()));
    let old = partitions_in(&dev, size / SECTOR);
    for p in &cur.parts {
        zero(&dev, p.start, p.size.min(4 * MIB))?;
        if p.size > 8 * MIB {
            zero(&dev, p.start + p.size - MIB, MIB)?;
        }
    }
    zero(&dev, 0, 4 * MIB)?;
    zero(&dev, size - 4 * MIB, 4 * MIB)?;
    // what is left of the build area would look like someone's data the next time the drive is listed
    for at in disks::places_between(size) {
        zero(&dev, at, MIB)?;
    }
    flush(&dev)?;
    reread(&dev);
    unsafe { libc::sync() };
    forget_entries(&old, note);
    note("the drive is blank again");
    Ok(())
}

trait Excl {
    fn custom_flags_excl(&mut self) -> &mut Self;
}
impl Excl for OpenOptions {
    /// O_EXCL on a block device: refused while anything has it mounted or open exclusively.
    fn custom_flags_excl(&mut self) -> &mut Self {
        use std::os::unix::fs::OpenOptionsExt;
        self.custom_flags(libc::O_EXCL)
    }
}

pub fn esp_mounted() -> bool {
    fs::read_to_string("/proc/mounts").unwrap_or_default().lines().any(|l| l.split(' ').nth(1) == Some(ESP_MNT))
}

/// The end of the log an interrupted installation left on the boot partition of one of this PC's drives. Looked for
/// only when asked (the debug port): partitions are mounted read-only, one at a time, and let go again.
pub fn previous_log() -> Option<String> {
    let mnt = "/run/anathema/previous";
    let _ = fs::create_dir_all(mnt);
    let mut found = None;
    for d in disks::list() {
        if d.refusal == Some(crate::model::Refusal::BootMedium) {
            continue;
        }
        let part = format!("/dev/{}", disks::part_name(&d.id, 1));
        if !Path::new(&part).exists() || run("mount", &["-t", "vfat", "-o", "ro,nodev,nosuid,noexec", &part, mnt]).is_err() {
            continue;
        }
        let dir = Path::new(mnt).join(LOG_DIR);
        let mut text = String::new();
        // the installer's own log last: it is what a reader wants the end of
        for name in ["kernel.log", "installer.log"] {
            if let Ok(bytes) = fs::read(dir.join(name)) {
                let tail = &bytes[bytes.len().saturating_sub(96 * 1024)..];
                text.push_str(&format!("==== {name} on {} ({} bytes, the end of it) ====\n{}\n", d.model, bytes.len(), String::from_utf8_lossy(tail)));
            }
        }
        let _ = run("umount", &[mnt]);
        if !text.is_empty() {
            found = Some(text);
            break;
        }
    }
    found
}

/// Where the installer's USB drive is mounted for a moment while a log is copied onto it.
const STICK_MNT: &str = "/run/anathema/stick";

/// The partition of the installer's own USB drive that carries the label ANATHEMA, if the PC was started from one.
fn stick_partition() -> Option<PathBuf> {
    let boot = fs::read_to_string("/run/anathema/boot-disk").ok()?.trim().to_string();
    if boot.is_empty() {
        return None;
    }
    let mut parts: Vec<String> = fs::read_dir(format!("/sys/block/{boot}")).ok()?.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| n.starts_with(&boot)).collect();
    parts.sort();
    parts.into_iter().map(|n| PathBuf::from(format!("/dev/{n}"))).find(|p| File::open(p).map(|f| disks::probe(&f, 0)).is_ok_and(|(fs, label)| fs == "FAT32" && label == "ANATHEMA"))
}

/// Copies the log to `logs/` on the installer's USB drive, one file per call, named by time and reason. The text is
/// already free of passwords. The stick is mounted only for this and let go of again.
pub fn save_log(reason: &str, text: &str) -> Result<String, String> {
    let part = stick_partition().ok_or("this PC was not started from the installer's USB drive")?;
    fs::create_dir_all(STICK_MNT).map_err(err(STICK_MNT))?;
    run("mount", &["-t", "vfat", "-o", "rw,nodev,nosuid,noexec,flush", &part.display().to_string(), STICK_MNT]).map_err(|e| format!("the USB drive cannot be written to ({e})"))?;
    let result = (|| -> Result<String, String> {
        let dir = Path::new(STICK_MNT).join("logs");
        fs::create_dir_all(&dir).map_err(err("the logs folder"))?;
        let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        let name = log_file_name(secs, reason);
        let file = File::create(dir.join(&name)).map_err(err("the log file"))?;
        std::io::Write::write_all(&mut &file, text.as_bytes()).map_err(err("the log file"))?;
        file.sync_all().map_err(err("the log file"))?;
        Ok(name)
    })();
    unsafe { libc::sync() };
    let _ = run("umount", &[STICK_MNT]);
    result
}

pub fn scratch_used() -> u64 {
    let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
    let p = std::ffi::CString::new(WORK).unwrap();
    if unsafe { libc::statvfs(p.as_ptr(), &mut s) } != 0 {
        return 0;
    }
    (s.f_blocks - s.f_bfree) as u64 * s.f_frsize as u64
}

fn copy_tree(from: &Path, to: &Path) -> Result<u64, String> {
    let mut n = 0;
    fs::create_dir_all(to).map_err(err("the boot partition"))?;
    for e in fs::read_dir(from).map_err(err("the boot files"))?.flatten() {
        let (src, dst) = (e.path(), to.join(e.file_name()));
        if src.is_dir() {
            n += copy_tree(&src, &dst)?;
        } else {
            n += fs::copy(&src, &dst).map_err(|e| format!("copying {}: {e}", src.display()))?;
        }
    }
    Ok(n)
}

/// Puts the core's finished `out` onto the drive: the macOS volume, then the boot partition.
pub fn write_system(target: &Target, out: &Path, progress: &(dyn Fn(u64, u64) + Sync), note: Note) -> Result<(), String> {
    // what the core built must hang together before any of it goes on the drive
    let uuid = fs::read_to_string(out.join("volume-uuid")).map_err(err("the volume's id"))?.trim().to_string();
    let tree = out.join("esp");
    let args = fs::read_to_string(tree.join("anathema/xargs.txt")).map_err(err("the boot arguments"))?;
    if uuid.len() != 36 || !args.split_whitespace().any(|a| a == format!("boot-uuid={uuid}")) {
        return Err("the boot files do not name the volume that was built".into());
    }
    for f in ["EFI/BOOT/BOOTX64.EFI", "anathema/xkernel", "anathema/xkc.bin"] {
        if fs::metadata(tree.join(f)).map(|m| m.len()).unwrap_or(0) == 0 {
            return Err(format!("the boot files are incomplete: {f} is missing"));
        }
    }
    if out.join("apfs.img").exists() {
        // a core that built an image: it is moved onto the partition here
        let used: u64 = fs::read_to_string(out.join("apfs.used")).map_err(err("the volume's size"))?.trim().parse().map_err(err("the volume's size"))?;
        // opened for writing too: each piece is cut out of the image once it is safely on the drive
        let image = OpenOptions::new().read(true).write(true).open(out.join("apfs.img")).map_err(err("the volume"))?;
        let dst = open_partition(&ThisPc, &target.macos_dev, &target.disk, OpenOptions::new().read(true).write(true))?;
        let room = blk_size(&dst)?;
        if used == 0 || used > room || image.metadata().map(|m| m.len()).unwrap_or(0) < used {
            return Err(format!("the volume ({used} bytes) does not fit its partition ({room} bytes)"));
        }
        note(&format!("copying {} to {}", human_size(used), target.macos_dev.display()));
        // No second pass over 27 GB, and no second copy of it on the drive: the image is moved, not doubled. Each
        // chunk is written; every sixteenth (and the first and last) is flushed, read back from the drive itself and
        // compared; then the chunk is punched out of the image, which gives its room in the build area back.
        let chunk = 16 * MIB as usize;
        let (mut buf, mut check) = (vec![0u8; chunk], vec![0u8; chunk]);
        let blocks = used.div_ceil(chunk as u64);
        let mut checked = 0u64;
        for b in 0..blocks {
            let off = b * chunk as u64;
            let n = (used - off).min(chunk as u64) as usize;
            image.read_exact_at(&mut buf[..n], off).map_err(err("reading the volume"))?;
            dst.write_all_at(&buf[..n], off).map_err(err("writing the volume"))?;
            if b % 16 == 0 || b + 1 == blocks {
                dst.sync_data().map_err(err("flushing the volume"))?;
                // forget the cached copy, so the read really comes from the drive
                unsafe { libc::posix_fadvise(dst.as_raw_fd(), off as libc::off_t, n as libc::off_t, libc::POSIX_FADV_DONTNEED) };
                dst.read_exact_at(&mut check[..n], off).map_err(err("reading the drive back"))?;
                if buf[..n] != check[..n] {
                    return Err(format!("the drive did not keep what was written to it (at byte {off})"));
                }
                checked += 1;
                // everything before this point is on the drive: the image may let go of it
                unsafe { libc::fallocate(image.as_raw_fd(), libc::FALLOC_FL_PUNCH_HOLE | libc::FALLOC_FL_KEEP_SIZE, 0, (off + n as u64) as libc::off_t) };
            }
            progress(off + n as u64, used);
        }
        dst.sync_all().map_err(err("flushing the volume"))?;
        note(&format!("the volume is on the drive; {checked} of its {blocks} pieces were read back and match"));
    } else {
        // the core wrote the volume onto the partition itself (build --target) and read samples of it back; here it
        // is only checked that an APFS container really starts there
        let dst = open_partition(&ThisPc, &target.macos_dev, &target.disk, OpenOptions::new().read(true))?;
        let mut head = [0u8; 4096];
        dst.read_exact_at(&mut head, 0).map_err(err("reading the macOS partition"))?;
        if &head[32..36] != b"NXSB" {
            return Err("the macOS volume is not on its partition".into());
        }
        note(&format!("the volume is on {} (written there by the core)", target.macos_dev.display()));
        progress(1, 1);
    }

    note("writing the boot partition");
    if !esp_mounted() {
        // an installation that is carried on after the installer was started again: the partition is there already
        fs::create_dir_all(ESP_MNT).map_err(err(ESP_MNT))?;
        let _held = open_partition(&ThisPc, &target.esp_dev, &target.disk, OpenOptions::new().read(true))?;
        run("mount", &["-t", "vfat", "-o", "nodev,nosuid,noexec,flush", &target.esp_dev.display().to_string(), ESP_MNT])?;
    }
    let mnt = ESP_MNT;
    // The loader does not get its name here. A firmware starts `\EFI\BOOT\BOOTX64.EFI` from any FAT partition it can
    // read, whatever the partition table calls it: with the loader in place and the table not yet final, a PC that
    // lost power in those seconds started the macOS kernel, which then waited for a root device for ever (seen in
    // QEMU, 2026-12-19). So the loader's folder waits under another name, and `finish` gives it its real one as the
    // very last step, after the final partition table is on the drive.
    let efi = Path::new(mnt).join("EFI");
    if efi.exists() {
        fs::remove_dir_all(&efi).map_err(err("an earlier loader on the boot partition"))?;
    }
    let data = copy_tree(&tree.join("anathema"), &Path::new(mnt).join("anathema"))?;
    unsafe { libc::sync() };
    let bytes = data + copy_tree(&tree.join("EFI"), &Path::new(mnt).join("anathema").join(LOADER_PENDING))?;
    unsafe { libc::sync() };
    // with another system in this PC the loader goes to its own path: a firmware makes an entry of its own for a drive
    // that has a file at the removable path, and many put that entry first
    let gone = gone_for(target.unique[0]);
    let other = scan(&target.disk, &target.place, &gone).0;
    // the boot entries, minutes from now, have to fit the files written here
    *BESIDE.lock().unwrap() = Some((target.unique[0], other.clone()));
    if !matches!(other, Scan::None) {
        // the loader moves beside the menu; the menu takes the removable path and has the person's choice
        let pending = Path::new(mnt).join("anathema").join(LOADER_PENDING);
        let menu = menu_program()?;
        fs::create_dir_all(pending.join("Anathema")).map_err(err("the loader's folder"))?;
        fs::rename(pending.join("BOOT/BOOTX64.EFI"), pending.join("Anathema/BOOTX64.EFI")).map_err(err("placing the loader"))?;
        fs::write(pending.join("Anathema/menu.efi"), &menu).map_err(err("placing the start menu"))?;
        fs::write(pending.join("BOOT/BOOTX64.EFI"), &menu).map_err(err("placing the start menu"))?;
        for folder in ["BOOT", "Anathema"] {
            fs::write(pending.join(folder).join(crate::bootmove::HIDE_FROM_OPENCORE), "Disabled").map_err(err("placing the start menu"))?;
        }
        let settings = match &other {
            Scan::Named(o) => crate::bootmove::settings(&o.loader, &o.name, *CHOSEN.lock().unwrap() == Start::MacOs),
            Scan::Unclear(on, old) => crate::bootmove::unread_settings(on, *old, *CHOSEN.lock().unwrap() == Start::MacOs),
            Scan::None => unreachable!(),
        };
        fs::write(Path::new(mnt).join("anathema/start.cfg"), settings).map_err(err("the start menu's settings"))?;
        unsafe { libc::sync() };
        note("another system is in this PC: the start menu is in place of the loader, and starts what was chosen");
        if !gone.is_nothing() {
            fs::write(Path::new(mnt).join("anathema").join(GONE_FILE), gone.to_text()).map_err(err("the note of what was deleted"))?;
        }
    }
    note(&format!("boot files written: {} (the loader is not named yet)", human_size(bytes)));
    Ok(())
}

/// The last step of an installation: the loader's folder gets the name a firmware looks for. Before this the drive
/// starts nothing; after it everything it needs is there. A rename on FAT adds the new name before it takes the old
/// one away, so a cut in the middle leaves the loader under its old name, or under both.
fn name_loader(drives: &dyn Drives, target: &Target, note: Note) -> Result<(), String> {
    wait_for(&target.esp_dev)?;
    fs::create_dir_all(ESP_MNT).map_err(err(ESP_MNT))?;
    let held = open_partition(drives, &target.esp_dev, &target.disk, OpenOptions::new().read(true))?;
    run("mount", &["-t", "vfat", "-o", "nodev,nosuid,noexec,flush", &target.esp_dev.display().to_string(), ESP_MNT])?;
    drop(held);
    let r = (|| {
        let (pending, efi) = (Path::new(ESP_MNT).join("anathema").join(LOADER_PENDING), Path::new(ESP_MNT).join("EFI"));
        if pending.exists() {
            fs::rename(&pending, &efi).map_err(err("naming the loader"))?;
        }
        if !["BOOT/BOOTX64.EFI", "Anathema/BOOTX64.EFI"].iter().any(|f| fs::metadata(efi.join(f)).is_ok_and(|m| m.len() > 0)) {
            return Err("the loader is not on the boot partition".to_string());
        }
        // the two folders whose entries changed, then everything. A file system that cannot flush one folder alone is
        // no reason to fail here: the sync below covers it.
        for d in [Path::new(ESP_MNT).to_path_buf(), Path::new(ESP_MNT).join("anathema")] {
            let _ = File::open(&d).and_then(|f| f.sync_all());
        }
        unsafe { libc::sync() };
        Ok(())
    })();
    let u = run("umount", &[ESP_MNT]).or_else(|_| run("umount", &["-l", ESP_MNT]));
    unsafe { libc::sync() };
    r.and(u)?;
    note("the loader is in place: the drive can start macOS now");
    Ok(())
}

/// Unmounts and destroys the build area. With `ok`, also gives the partitions their real types, which is what
/// makes the drive bootable: until here nothing on it claimed to be.
pub fn finish(target: &Target, ok: bool, note: Note) -> Result<(), String> {
    *BOOT_ENTRY.lock().unwrap() = None;
    *OUTCOME.lock().unwrap() = None;
    unsafe { libc::sync() };
    let mut first_error = None;
    let mut keep = |r: Result<(), String>| {
        if let Err(e) = r {
            first_error.get_or_insert(e);
        }
    };
    if esp_mounted() {
        // the log stays on the boot partition, finished or not: it is what a bug report needs
        keep(run("umount", &[ESP_MNT]).or_else(|_| run("umount", &["-l", ESP_MNT])));
    }
    if Path::new(WORK).exists() && fs::read_to_string("/proc/mounts").unwrap_or_default().lines().any(|l| l.split(' ').nth(1) == Some(WORK)) {
        note("closing the build area");
        keep(run("umount", &[WORK]).or_else(|_| run("umount", &["-l", WORK])));
    }
    // with the mapping gone its key is gone: what the build left behind cannot be read by anyone
    let _ = dm(DM_DEV_REMOVE, DM_NAME, None);
    let finished = finish_on(&ThisPc, target, ok, note);
    match first_error {
        Some(e) => Err(e),
        None => finished,
    }
}

/// The part of `finish` that writes to the drive. Since `prepare` the drive was let go of and hours have passed: it is
/// opened by name once more, so it is made sure once more that this is the same one.
fn finish_on(drives: &dyn Drives, target: &Target, ok: bool, note: Note) -> Result<(), String> {
    let mut first_error = None;
    let mut keep = |r: Result<(), String>| {
        if let Err(e) = r {
            first_error.get_or_insert(e);
        }
    };
    let dev = open_drive(drives, &target.disk, OpenOptions::new().read(true).write(true)).map_err(|e| format!("the drive changed while it was being installed to: {e}"))?;
    let sectors = target.disk.size / SECTOR;
    let (mut table, _) = read_table_repairing(&dev, sectors).map_err(|e| e.text)?;
    let ours = |t: &Table, i: usize| t.used().into_iter().find(|e| e.unique == target.unique[i]);
    let Some(build) = ours(&table, 2) else {
        return Err("the build area's partition is not in the table any more".into());
    };
    // The build area's blocks are handed back to the drive (TRIM): an SSD gets its spare room back, and what was
    // there is gone for good. A drive that cannot do this says so and nothing is lost by it.
    {
        const BLKDISCARD: libc::c_ulong = 0x1277;
        let range = [build.first * SECTOR, (build.last + 1 - build.first) * SECTOR];
        if unsafe { libc::ioctl(dev.as_raw_fd(), BLKDISCARD as libc::Ioctl, &range) } == 0 {
            note("the build area was given back to the drive");
        }
    }
    if ok {
        note("marking the drive bootable");
        // a few megabytes at the front of the old build area, so nothing there looks like a file system
        keep(zero(&dev, build.first * SECTOR, 4 * MIB));
        let before = table.clone();
        let (Some(esp), Some(mac)) = (ours(&table, 0), ours(&table, 1)) else {
            return Err("the boot or macOS partition is not in the table any more".into());
        };
        // the same partitions with the same ids, now as what they are; the build area is not among them
        table.retype(target.unique[0], ESP_GUID);
        table.retype(target.unique[1], APFS_GUID);
        table.remove(build.number);
        // only our three entries may differ from what was there: on a drive that keeps other systems, those are
        // what matters
        if !gpt::others_unchanged(&before, &table, &[esp.number, mac.number, build.number], &[]) {
            return Err("finishing would change a partition that is not ours, so the table was not written".into());
        }
        let written = write_table(&dev, &table).and_then(|_| {
            let after = read_back(&dev, sectors)?;
            if gpt::others_unchanged(&before, &after, &[esp.number, mac.number, build.number], &[]) { Ok(()) } else { Err("another partition changed while finishing".to_string()) }
        });
        let _ = dev.sync_all();
        unsafe { libc::sync() };
        // only a drive whose final table is written and flushed gets a loader a firmware can find
        let named = if written.is_ok() { name_loader(drives, target, note) } else { Ok(()) };
        let loader_in_place = written.is_ok() && named.is_ok();
        keep(written);
        keep(named);
        // the boot entry comes last, and only for a drive that can start: it is the one thing outside this drive
        if loader_in_place && target.disk.bus != Bus::Usb {
            boot_next(target, &esp, note);
        }
    }
    let _ = dev.sync_all();
    unsafe { libc::sync() };
    match first_error {
        Some(e) => Err(e),
        None => Ok(()),
    }
}

const EFIVARS: &str = "/sys/firmware/efi/efivars";

/// What the last finished installation told the firmware (for the Done screen, which has to say what is true).
static BOOT_ENTRY: std::sync::Mutex<Option<BootEntry>> = std::sync::Mutex::new(None);

pub fn last_boot_entry() -> Option<BootEntry> {
    BOOT_ENTRY.lock().unwrap().clone()
}

/// The unique ids of the partitions in a drive's table, as far as it can be read (a drive without one has none).
fn partitions_in(dev: &File, sectors: u64) -> Vec<[u8; 16]> {
    gpt::entries_to_look_at(dev, sectors).iter().map(|e| e.unique).collect()
}

/// The variables are mounted read-only while the installer runs; they are opened only around a change of ours.
fn with_efivars<T>(f: impl FnOnce(&Path) -> T) -> Option<T> {
    let vars = Path::new(EFIVARS);
    if !vars.is_dir() {
        return None;
    }
    let _ = run("mount", &["-o", "remount,rw", EFIVARS]);
    let r = f(vars);
    let _ = run("mount", &["-o", "remount,ro", EFIVARS]);
    Some(r)
}

/// Takes the firmware entries of ours for partitions that are gone out of the boot order and out of the firmware.
/// Entries of other systems are never touched: only one with our label for one of exactly these partitions goes.
fn forget_entries(partitions: &[[u8; 16]], note: Note) {
    if partitions.is_empty() {
        return;
    }
    for n in with_efivars(|vars| efi::remove_ours(vars, partitions)).unwrap_or_default() {
        note(&format!("UEFI boot entry Boot{n:04X} of the removed installation taken out of the boot order and removed"));
    }
}

/// Tells the firmware about the new system. Alone in the PC: the entry is the next start, and the drive also starts by
/// itself through the removable path. With another system: the order the person chose, and nothing for one start.
fn boot_next(target: &Target, esp: &gpt::Entry, note: Note) {
    let ours = crate::bootmove::Esp { number: esp.number, first_lba: esp.first, sectors: esp.last + 1 - esp.first, unique: target.unique[0] };
    // what the files on the boot partition were written for. Looking again could give another answer (a drive plugged in
    // or gone since), and an entry for a start menu that is not there starts nothing
    let other = BESIDE.lock().unwrap().clone().filter(|(id, _)| *id == target.unique[0]).map(|(_, s)| s).unwrap_or_else(|| scan(&target.disk, &target.place, &gone_for(target.unique[0])).0);
    let result = with_efivars(|vars| {
        // what was there before, for anyone who has to put it back by hand: the log is copied to the USB drive
        for line in efi::snapshot(vars) {
            note(&format!("before the boot entry: {line}"));
        }
        match &other {
            // an entry for a partition that has just been erased names nothing any more
            Scan::None => Some(match efi::add_entry_among(vars, &ours.option(efi::LOADER_PATH), target.unique[0], Some(&present_partitions())) {
                // the system that was deleted left its boot partition behind, with a loader at the removable path that
                // a firmware may still try. With no other system in the PC, macOS goes first
                BootEntry::OnceOnly { number, .. } if REMOVED_FIRST.load(std::sync::atomic::Ordering::Relaxed) && efi::put_first(vars, number) => BootEntry::Listed { number },
                entry => entry,
            }),
            Scan::Named(o) => {
                let asked = *CHOSEN.lock().unwrap();
                match efi::arrange(vars, &ours.option(efi::OWN_PATH), target.unique[0], &o.loader, asked == Start::MacOs) {
                    Ok(done) => {
                        note(&format!("boot entries: macOS Boot{:04X}, {} Boot{:04X}; {}", done.ours, o.loader.label, done.other, if done.kept { "the order is as chosen" } else { "the PC did not keep the chosen order, the old one is back" }));
                        *OUTCOME.lock().unwrap() = Some(Outcome { other: o.name.clone(), asked, kept: done.kept, unread: false, old: false });
                        Some(BootEntry::Listed { number: done.ours })
                    }
                    Err(why) => {
                        note(&format!("the boot order could not be set: {why}"));
                        *OUTCOME.lock().unwrap() = Some(Outcome { other: o.name.clone(), asked, kept: false, unread: false, old: false });
                        Some(BootEntry::None { why })
                    }
                }
            }
            // a drive that could not be read may hold a system: ours is listed last, its start menu waits, and nothing of
            // theirs is moved
            Scan::Unclear(on, old) => {
                let asked = *CHOSEN.lock().unwrap();
                *OUTCOME.lock().unwrap() = Some(Outcome { other: on.clone(), asked, kept: false, unread: true, old: *old });
                Some(efi::add_listed(vars, &ours.option(efi::OWN_PATH), target.unique[0]))
            }
        }
    })
    .flatten()
    .unwrap_or(BootEntry::None { why: "this PC did not start in UEFI mode".into() });
    note(&match &result {
        BootEntry::Listed { number } => format!("UEFI boot entry Boot{number:04X} is in the boot order"),
        BootEntry::OnceOnly { number, why } => format!("UEFI boot entry Boot{number:04X} made, the boot order was not changed ({why})"),
        BootEntry::None { why } => format!("no UEFI boot entry was added ({why}); choose the new drive in the PC's boot menu"),
    });
    *BOOT_ENTRY.lock().unwrap() = Some(result);
}

// ---- the other system -------------------------------------------------------------------------------------------

/// What the person chose, and what the PC kept of it.
static CHOSEN: std::sync::Mutex<Start> = std::sync::Mutex::new(Start::Other);
static OUTCOME: std::sync::Mutex<Option<Outcome>> = std::sync::Mutex::new(None);

pub fn choose_start(start: Start) {
    *CHOSEN.lock().unwrap() = start;
}

pub fn last_outcome() -> Option<Outcome> {
    OUTCOME.lock().unwrap().clone()
}

/// A system on a partition that stays on the drive was found to be deleted, and its entries were taken out.
static REMOVED_FIRST: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// What goes with this installation, seen while it was still there, for the boot partition with this id.
static GONE: std::sync::Mutex<Option<([u8; 16], Gone)>> = std::sync::Mutex::new(None);

fn gone_for(boot_partition: [u8; 16]) -> Gone {
    GONE.lock().unwrap().clone().filter(|(id, _)| *id == boot_partition).map(|(_, g)| g).unwrap_or_default()
}

/// Every partition of every drive that the installer can list, as what it is to a system. `each` gets the drive, the
/// partition, its entry in a GPT, the drive open for reading, and for NTFS whether Windows was found in it.
fn each_partition(drives: &[Disk], mut each: impl FnMut(&Disk, &Part, Option<&gpt::Entry>, &File, Option<bool>)) -> bool {
    let mut all_read = true;
    for d in drives.iter().filter(|d| d.refusal != Some(crate::model::Refusal::BootMedium)) {
        let Ok(dev) = File::open(dev_of_disk(&d.id)) else {
            all_read = false;
            continue;
        };
        all_read &= !d.unrecognised && !gpt::has_4k_table(&dev);
        let entries = gpt::entries_to_look_at(&dev, d.size / SECTOR);
        for p in &d.parts {
            let e = entries.iter().find(|e| e.number == p.number);
            let windows = if p.fs == "NTFS" { crate::ntfs::windows_in(&dev, p.start, p.size) } else { None };
            each(d, p, e, &dev, windows);
        }
    }
    all_read
}

/// What deleting these partitions, or erasing the drive, takes away. Read before anything is written.
fn gone_of(target: &Disk, place: &Place) -> Gone {
    let mut gone = Gone::default();
    each_partition(&disks::list(), |d, p, e, dev, windows| {
        let goes = d.id == target.id && match place {
            Place::Whole => true,
            Place::Beside(r) | Place::Instead(r) => r.gone.contains(&p.number),
        };
        if !goes {
            return;
        }
        // one that an interrupted installation had begun on says nothing any more about what it was
        let held = if p.given_up { Holds { windows: true, linux: true } } else { gone::may_have_held(&p.fs, windows) };
        gone.held.windows |= held.windows;
        gone.held.linux |= held.linux;
        gone.ids.extend(gone::id_at(dev, p.start, &p.fs));
        gone.partitions.extend(e.map(|e| e.unique));
    });
    gone
}

/// What is left once that has happened: everything else, of every drive.
fn left_after(target: &Disk, place: &Place, gone: &Gone) -> Left {
    let mut left = Left::default();
    let all_read = each_partition(&disks::list(), |d, p, e, dev, windows| {
        if d.id == target.id && matches!(place, Place::Whole) || e.is_some_and(|e| gone.partitions.contains(&e.unique)) {
            return;
        }
        let could = gone::could_hold(e.map_or("", |e| e.kind.as_str()), &p.fs, windows, p.blank, p.size);
        left.could_hold.windows |= could.windows;
        left.could_hold.linux |= could.linux;
        left.ids.extend(gone::id_at(dev, p.start, &p.fs));
        left.hidden |= (could.windows || could.linux) && matches!(p.fs.as_str(), "" | "BitLocker" | "LVM" | "encrypted (LUKS)");
    });
    if !all_read {
        left.could_hold = Holds { windows: true, linux: true };
        left.hidden = true;
    }
    left
}

/// Our boot partitions of installations whose macOS goes now: their entries would start nothing.
fn old_installations(target: &Disk, place: &Place) -> Vec<[u8; 16]> {
    let Some(region) = place.region() else { return vec![] };
    let ours = |p: &Part| p.name == NAME_MACOS;
    if !target.parts.iter().any(|p| ours(p) && region.gone.contains(&p.number)) || target.parts.iter().any(|p| ours(p) && !region.gone.contains(&p.number)) {
        return vec![];
    }
    let Ok(dev) = File::open(dev_of_disk(&target.id)) else { return vec![] };
    gpt::entries_to_look_at(&dev, target.size / SECTOR).iter().filter(|e| e.name == NAME_ESP).map(|e| e.unique).collect()
}

/// Takes what was deleted out of the boot list. Every entry is in the log before it goes.
fn forget_dead(dead: &[efi::Loader], gone: &Gone, installs: &[[u8; 16]], note: Note) {
    let folders: Vec<([u8; 16], String)> = dead.iter().filter_map(|l| gone::folder(&l.path).map(|f| (l.unique, f))).collect();
    let present = present_partitions();
    let vanished: Vec<[u8; 16]> = gone.partitions.iter().filter(|p| !present.contains(p)).copied().collect();
    if folders.is_empty() && vanished.is_empty() && installs.is_empty() {
        return;
    }
    with_efivars(|vars| {
        for line in efi::snapshot(vars) {
            note(&format!("before removing what was deleted: {line}"));
        }
        for n in efi::remove_dead(vars, &folders, &vanished).into_iter().chain(efi::remove_ours(vars, installs)) {
            note(&format!("boot entry Boot{n:04X} started something that was deleted, and was removed"));
        }
    });
}

/// What `write_system` found, for the boot partition with this id.
static BESIDE: std::sync::Mutex<Option<([u8; 16], Scan)>> = std::sync::Mutex::new(None);

#[derive(Clone)]
struct Found {
    /// "Windows on Samsung SSD 870"
    name: String,
    on: String,
    loader: efi::Loader,
}

#[derive(Clone)]
enum Scan {
    None,
    Named(Box<Found>),
    /// a drive with nothing the menu can start; true: it was read and holds an old system
    Unclear(String, bool),
}

/// Whether a drive without a GPT may start a system: a partition marked active (Windows in BIOS mode, older Linux), or
/// an EFI system partition in an MBR table.
fn mbr_may_start(sector: &[u8]) -> bool {
    sector.len() >= 512 && sector[510..512] == [0x55, 0xaa] && sector[446..510].chunks_exact(16).any(|p| (p[0] == 0x80 && p[4] != 0) || p[4] == 0xef)
}

/// The rank of a loader for whose system no partition is to be seen (`gone::finds_nothing`): behind every other.
const LAST: usize = 100;

/// What to call the system behind a boot partition whose only loader (`bytes`) is at the removable path. None: it is
/// not a program, or it is the start menu of another installation of ours.
fn fallback_system(bytes: &[u8], systems: &[String]) -> Option<String> {
    if !bytes.starts_with(b"MZ") || crate::bootmove::is_menu(bytes) {
        return None;
    }
    // the drive's one other system says what it is. With none or several, nothing does
    let others: Vec<&String> = systems.iter().filter(|s| !s.starts_with("macOS") && *s != crate::model::UNFINISHED).collect();
    Some(match others[..] {
        [one] => one.clone(),
        _ => "the system".to_string(),
    })
}

/// Loader files that say which system they are, most telling first.
const KNOWN: &[(&str, &str, &str)] = &[
    // first: where OpenCore is, it is usually what the PC starts, and it starts the others
    ("EFI/OC/OpenCore.efi", "OpenCore", "OpenCore"),
    ("EFI/Microsoft/Boot/bootmgfw.efi", "Windows", "Windows Boot Manager"),
    ("EFI/ubuntu/shimx64.efi", "Ubuntu", "Ubuntu"),
    ("EFI/fedora/shimx64.efi", "Fedora", "Fedora"),
    ("EFI/debian/shimx64.efi", "Debian", "Debian"),
    ("EFI/opensuse/shimx64.efi", "openSUSE", "openSUSE"),
    ("EFI/arch/grubx64.efi", "Arch Linux", "Arch Linux"),
    ("EFI/Pop/shimx64.efi", "Pop!_OS", "Pop!_OS"),
    ("EFI/systemd/systemd-bootx64.efi", "Linux", "Linux Boot Manager"),
];

/// Looks, read only, for another system's loader on every boot partition that will still be there: not the installer's
/// drive, not ours, and not anything on a drive that is being erased whole.
fn scan(target: &Disk, place: &Place, gone: &Gone) -> (Scan, Vec<efi::Loader>) {
    let left = left_after(target, place, gone);
    // loaders whose system was deleted: their files stay, as everything on a boot partition does
    let mut dead: Vec<efi::Loader> = vec![];
    let mut unclear: Option<(String, bool)> = None;
    // every loader there is, with its place in KNOWN
    let mut found: Vec<(usize, Found)> = vec![];
    for d in disks::list().iter().filter(|d| d.refusal != Some(crate::model::Refusal::BootMedium) && !(d.id == target.id && matches!(place, Place::Whole))) {
        let Ok(dev) = File::open(dev_of_disk(&d.id)) else { continue };
        let entries = gpt::entries_to_look_at(&dev, d.size / SECTOR);
        // a drive that was changed from GPT to MBR often still has the old GPT: what its MBR says counts
        let mut first = [0u8; 512];
        let entries = if dev.read_exact_at(&mut first, 0).is_ok() && mbr_has_replaced_the_gpt(&first) { vec![] } else { entries };
        // 4096-byte sectors: not read in this version, and never called empty
        let large_sectors = gpt::has_4k_table(&dev);
        if starts_in_bios_mode(&entries) && d.bus != Bus::Usb {
            unclear.get_or_insert_with(|| (d.friendly(), true));
        }
        let nothing_there = entries.is_empty();
        let mut esps: Vec<Esp> = entries
            .into_iter()
            .filter(|e| e.kind == ESP_GUID && e.name != NAME_ESP)
            .map(|e| Esp { number: e.number, first: e.first, sectors: e.last + 1 - e.first, unique: e.unique, mbr: false })
            .collect();
        if nothing_there {
            let mut first = [0u8; 512];
            let read = dev.read_exact_at(&mut first, 0).map(|_| first);
            let something = !d.parts.is_empty() || d.unrecognised || large_sectors;
            // (not a USB drive: it is taken out again, and nothing on it is what this PC starts)
            match without_gpt(read.ok(), something && d.bus != Bus::Usb, !d.systems.is_empty() && d.bus != Bus::Usb) {
                Looks::Nothing => {}
                Looks::Unread => {
                    unclear.get_or_insert_with(|| (d.friendly(), false));
                }
                Looks::Old => {
                    unclear.get_or_insert_with(|| (d.friendly(), true));
                }
                Looks::Search(found) => esps = found,
            }
        }
        for e in esps {
            let at = Path::new("/run/anathema/other-esp");
            if fs::create_dir_all(at).is_err() || run("mount", &["-t", "vfat", "-o", "nodev,nosuid,noexec,ro", &dev_of(&d.id, e.number).display().to_string(), &at.display().to_string()]).is_err() {
                unclear.get_or_insert_with(|| (d.friendly(), false));
                continue;
            }
            let there = |p: &str| fs::metadata(at.join(p)).is_ok_and(|m| m.len() > 0);
            let before = found.len();
            // the bytes of the deleted systems' loaders: a copy of one at the removable path is nobody's either
            let mut dead_files: Vec<Vec<u8>> = vec![];
            let mut add = |rank: usize, system: &str, label: &str, path: String| {
                let loader = efi::Loader { label: label.to_string(), partition: e.number, first_lba: e.first, sectors: e.sectors, unique: e.unique, path, mbr: e.mbr };
                let dir = gone::folder(&loader.path);
                let config = dir.as_ref().and_then(|dir| fs::read(at.join("EFI").join(dir).join("grub.cfg")).ok()).map(|b| String::from_utf8_lossy(&b).into_owned());
                let deleted = !gone.is_nothing() && dir.as_ref().is_some_and(|dir| gone::starts_nothing(dir, config.as_deref(), gone, &left));
                let rank = if dir.as_ref().is_some_and(|dir| gone::finds_nothing(dir, config.as_deref(), &left)) { rank + LAST } else { rank };
                if deleted {
                    dead_files.extend(fs::read(at.join(loader.path.trim_start_matches('\\').replace('\\', "/"))).ok());
                    dead.push(loader);
                } else {
                    found.push((rank, Found { name: format!("{system} on {}", d.friendly()), on: d.friendly(), loader }));
                }
            };
            // several systems can share one boot partition
            for (i, (path, system, label)) in KNOWN.iter().enumerate().filter(|(_, k)| there(k.0)) {
                add(i, system, label, format!("\\{}", path.replace('/', "\\")));
            }
            for (label, path) in with_efivars(|vars| efi::named_files(vars, e.unique)).unwrap_or_default() {
                let file = path.trim_start_matches('\\').replace('\\', "/");
                if there(&file) && !KNOWN.iter().any(|k| k.0.eq_ignore_ascii_case(&file)) {
                    add(KNOWN.len(), &label, &label, path);
                }
            }
            // no loader that says what it is, and no entry: a system that starts through the removable path only
            if found.len() == before {
                let file = fs::read(at.join("EFI/BOOT/BOOTX64.EFI")).ok().filter(|b| !crate::bootmove::is_our_loader(b) && !dead_files.contains(b));
                match file.as_deref().and_then(|b| fallback_system(b, &d.systems)) {
                    // a USB drive is taken out again: it is never what the menu is set up to start
                    Some(system) if d.bus != Bus::Usb => {
                        let label = if system == "the system" { "Other system" } else { &system }.to_string();
                        let loader = efi::Loader { label, partition: e.number, first_lba: e.first, sectors: e.sectors, unique: e.unique, path: "\\EFI\\BOOT\\BOOTX64.EFI".to_string(), mbr: e.mbr };
                        // after every loader that says what it is, and still one that is to be seen
                        found.push((KNOWN.len() + 1, Found { name: format!("{system} on {}", d.friendly()), on: d.friendly(), loader }));
                    }
                    _ if file.is_some() => {
                        unclear.get_or_insert_with(|| (d.friendly(), false));
                    }
                    _ => {}
                }
            }
            let _ = run("umount", &[&at.display().to_string()]);
        }
    }
    found.sort_by_key(|(rank, _)| *rank);
    // the one this PC starts now stays the one it starts. Only when the boot order leads to none of them does it matter
    // which one we know best
    // one whose system is not to be seen is asked for only when there is nothing else
    let seen = found.iter().filter(|(rank, _)| *rank < LAST).count();
    let loaders: Vec<efi::Loader> = found.iter().take(if seen > 0 { seen } else { found.len() }).map(|(_, f)| f.loader.clone()).collect();
    let first = with_efivars(|vars| efi::started_first(vars, &loaders)).flatten().unwrap_or(0);
    let other = match (found.into_iter().nth(first), unclear) {
        (Some((_, f)), _) => Scan::Named(Box::new(f)),
        (None, Some((on, old))) => Scan::Unclear(on, old),
        (None, None) => Scan::None,
    };
    (other, dead)
}

/// The time zone of a system on this PC's own drives: Windows from its registry, Linux from /etc/localtime. Each
/// partition is mounted read-only for this (ext4 without replaying its journal), so nothing on it changes. A file
/// system this cannot read (BitLocker, btrfs, ...) is passed over.
pub fn other_time_zone(disks: &[Disk]) -> Option<String> {
    let windows = |at: &Path| {
        let hive = at.join("Windows/System32/config/SYSTEM");
        // a real one is some tens of megabytes
        fs::metadata(&hive).ok().filter(|m| m.is_file() && m.len() < 256 << 20)?;
        crate::winzone::time_zone(&fs::read(hive).ok()?)
    };
    let linux = |at: &Path| {
        let link = fs::read_link(at.join("etc/localtime")).ok()?;
        link.to_str()?.split_once("zoneinfo/").map(|(_, z)| z.to_string())
    };
    let look = |names: &[&str], kind: &str, how: &str, read: &dyn Fn(&Path) -> Option<String>| {
        disks.iter().filter(|d| d.bus != Bus::Usb).find_map(|d| {
            d.parts.iter().filter(|p| names.contains(&p.fs.as_str()) && p.size > 4 << 30).find_map(|p| {
                let at = Path::new("/run/anathema/other-zone");
                fs::create_dir_all(at).ok()?;
                run("mount", &["-t", kind, "-o", how, &dev_of(&d.id, p.number).display().to_string(), &at.display().to_string()]).ok()?;
                let found = read(at);
                let _ = run("umount", &[&at.display().to_string()]).or_else(|_| run("umount", &["-l", &at.display().to_string()]));
                found
            })
        })
    };
    look(&["NTFS"], "ntfs3", "ro,nodev,nosuid,noexec", &windows).or_else(|| look(&["ext4", "ext3"], "ext4", "ro,noload,nodev,nosuid,noexec", &linux))
}

pub fn other_system(disk: &Disk, place: &Place) -> OtherSystem {
    match scan(disk, place, &gone_of(disk, place)).0 {
        Scan::None => OtherSystem::None,
        Scan::Named(f) => OtherSystem::Named { name: f.name, on: f.on },
        Scan::Unclear(on, old) => OtherSystem::Unclear { on, old },
    }
}

/// The start menu, as the installer image carries it.
fn menu_program() -> Result<Vec<u8>, String> {
    let at = "/usr/share/anathema/start-menu.efi";
    fs::read(at).map_err(err(at)).and_then(|b| if b.is_empty() { Err(format!("{at} is empty")) } else { Ok(b) })
}

/// A boot partition to look into.
#[derive(Debug, PartialEq)]
struct Esp {
    number: u32,
    first: u64,
    sectors: u64,
    unique: [u8; 16],
    mbr: bool,
}

/// What a drive without readable GPT entries is.
#[derive(Debug, PartialEq)]
enum Looks {
    /// no system: blank, or a drive that only holds files
    Nothing,
    /// an old (MBR) drive with EFI partitions, to be searched like the others
    Search(Vec<Esp>),
    /// read, and it holds an old kind of system
    Old,
    /// it could not be read, and may hold one
    Unread,
}

fn mbr_has_replaced_the_gpt(first: &[u8; 512]) -> bool {
    let kinds: Vec<u8> = (0..4).map(|i| first[446 + 16 * i + 4]).filter(|k| *k != 0).collect();
    // a boot sector of a file system has no such table: its flags are neither 0 nor 0x80
    let table = (0..4).all(|i| matches!(first[446 + 16 * i], 0 | 0x80));
    first[510..512] == [0x55, 0xaa] && table && !kinds.is_empty() && !kinds.contains(&0xee)
}

/// Whether the system on a GPT drive starts in BIOS mode: a partition for the BIOS start (Linux with GRUB) and no EFI
/// partition of somebody else's. Nothing on it can be started from here, but it is a system, and it must not be missed.
fn starts_in_bios_mode(entries: &[gpt::Entry]) -> bool {
    const BIOS_BOOT: &str = "21686148-6449-6E6F-744E-656564454649";
    entries.iter().any(|e| e.kind == BIOS_BOOT) && !entries.iter().any(|e| e.kind == ESP_GUID && e.name != NAME_ESP)
}

/// `first`: the drive's first sector, None when it could not be read. `something`: the drive list sees partitions or
/// something that is not zeros. `system`: the drive list names a system on it.
fn without_gpt(first: Option<[u8; 512]>, something: bool, system: bool) -> Looks {
    let Some(s) = first else { return if something { Looks::Unread } else { Looks::Nothing } };
    if s[510..512] != [0x55, 0xaa] {
        return if something { Looks::Unread } else { Looks::Nothing };
    }
    let parts: Vec<(u32, &[u8])> = (0..4).map(|i| (i as u32 + 1, &s[446 + 16 * i..462 + 16 * i])).filter(|(_, p)| p[4] != 0).collect();
    // the mark of a GPT drive whose entries we could not read (an empty GPT shows nothing at all)
    if parts.iter().any(|(_, p)| p[4] == 0xee) {
        return if something { Looks::Unread } else { Looks::Nothing };
    }
    let mut signature = [0u8; 16];
    signature[..4].copy_from_slice(&s[440..444]);
    let le = |b: &[u8]| u64::from(u32::from_le_bytes(b.try_into().unwrap_or_default()));
    let esps: Vec<Esp> = parts.iter().filter(|(_, p)| p[4] == 0xef).map(|(n, p)| Esp { number: *n, first: le(&p[8..12]), sectors: le(&p[12..16]), unique: signature, mbr: true }).collect();
    if !esps.is_empty() {
        Looks::Search(esps)
    } else if system || mbr_may_start(&s) {
        Looks::Old
    } else {
        Looks::Nothing
    }
}

fn dev_of_disk(id: &str) -> PathBuf {
    Path::new("/dev").join(id)
}

/// The unique ids of every partition of every drive as it is now.
fn present_partitions() -> Vec<[u8; 16]> {
    disks::list().iter().filter_map(|d| File::open(dev_of_disk(&d.id)).ok().map(|f| partitions_in(&f, d.size / SECTOR))).flatten().collect()
}

const BY_HAND: &str = "Nothing was changed. By hand: open the BIOS boot settings and put your other system’s drive, or “Windows Boot Manager”, first. In Windows, an administrator terminal can also do it: bcdedit /set \"{fwbootmgr}\" displayorder \"{bootmgr}\" /addfirst";

/// Our boot partition on this drive: its place, as a load option names it, and its node.
fn our_esp(drives: &dyn Drives, disk: &Disk) -> Result<(crate::bootmove::Esp, PathBuf), String> {
    let dev = open_drive(drives, disk, OpenOptions::new().read(true))?;
    let used = gpt::entries_to_look_at(&dev, disk.size / SECTOR);
    let esp = used.iter().find(|e| e.name == NAME_ESP).filter(|_| used.iter().any(|e| e.name == NAME_MACOS)).ok_or("this drive has no Anathema boot partition")?;
    Ok((crate::bootmove::Esp { number: esp.number, first_lba: esp.first, sectors: esp.last + 1 - esp.first, unique: esp.unique }, dev_of(&disk.id, esp.number)))
}

/// Runs `f` with our boot partition mounted.
fn with_esp<T>(disk: &Disk, writable: bool, f: impl FnOnce(&Path, crate::bootmove::Esp) -> Result<T, String>) -> Result<T, String> {
    if esp_mounted() {
        return Err("an installation is using the boot partition".into());
    }
    let (esp, node) = our_esp(&ThisPc, disk)?;
    wait_for(&node)?;
    let held = open_partition(&ThisPc, &node, disk, OpenOptions::new().read(true))?;
    fs::create_dir_all(ESP_MNT).map_err(err(ESP_MNT))?;
    let how = if writable { "nodev,nosuid,noexec,flush" } else { "nodev,nosuid,noexec,ro" };
    run("mount", &["-t", "vfat", "-o", how, &node.display().to_string(), ESP_MNT])?;
    drop(held);
    let r = f(Path::new(ESP_MNT), esp);
    unsafe { libc::sync() };
    let u = run("umount", &[ESP_MNT]).or_else(|_| run("umount", &["-l", ESP_MNT]));
    r.and_then(|v| u.map(|_| v))
}

/// What "Change which system starts first" found, before anything is touched.
pub fn boot_move_plan(disk: &Disk) -> Result<BootMovePlan, String> {
    if !Path::new(EFIVARS).is_dir() {
        return Err("This PC started in BIOS (“legacy”) mode, so its boot settings can’t be reached. Start the installer in UEFI mode.".into());
    }
    let (at_fallback, at_own, gone) = with_esp(disk, false, |root, _| {
        let (a, b) = crate::bootmove::places(root);
        Ok((a, b, gone_noted(root)))
    })?;
    if !at_fallback && !at_own {
        return Err(format!("This installer can’t be sure the start-up file on {} is Anathema’s. {BY_HAND}", disk.friendly()));
    }
    let mine = format!("Anathema on {}.", disk.friendly());
    let list = with_efivars(efi::boot_list).unwrap_or_default();
    // beside: our drive is not being erased, and our own partition is left out by its name
    let any = Region { start: 0, size: 0, gone: vec![] };
    match scan(disk, &Place::Beside(any), &gone).0 {
        Scan::Named(f) => Ok(BootMovePlan { list, can_go_back: !at_fallback, other: Some(f.name.clone()), unclear: None, found: vec![mine, format!("Also found: {}.", f.name)] }),
        Scan::Unclear(on, old) => Ok(BootMovePlan { list, can_go_back: !at_fallback, other: None, unclear: Some((on.clone(), old)), found: vec![mine, crate::model::unread_line(&on, old)] }),
        Scan::None if !at_fallback => Ok(BootMovePlan { list, can_go_back: true, other: None, unclear: None, found: vec![mine, "No other system was found on this PC.".into()] }),
        Scan::None => Err("No other system was found on this PC, so there is nothing to put first. Nothing was changed.".into()),
    }
}

/// One start of macOS, asked for on the screen. Our entry is used as it is; one is made, outside the boot order, when
/// there is none.
pub fn start_macos_once(disk: &Disk, note: Note) -> Result<(), String> {
    let (at_fallback, _) = with_esp(disk, false, |root, _| Ok(crate::bootmove::places(root)))?;
    let (esp, _) = our_esp(&ThisPc, disk)?;
    with_efivars(|vars| {
        let number = match efi::ours_numbers(vars, esp.unique).first().copied() {
            Some(n) => n,
            None => {
                // never one the boot order still lists: ours would get its place, perhaps the first
                let n = efi::new_entry_number(vars).ok_or("no free entry number")?;
                efi::write_var(vars, &efi::entry_file(n), &efi::variable(&esp.option(if at_fallback { efi::LOADER_PATH } else { efi::OWN_PATH }))).map_err(err("writing the boot entry"))?;
                n
            }
        };
        efi::start_once(vars, number).map_err(err("asking for one start of macOS"))?;
        if !at_fallback {
            efi::ask_menu_for_macos(vars).map_err(err("asking the start menu for one start of macOS"))?;
        }
        note(&format!("BootNext set to Boot{number:04X}, as asked: macOS starts once"));
        Ok(())
    })
    .ok_or("this PC did not start in UEFI mode")?
}

/// `start`: which system to put first; None is the way back to a drive that starts by itself. Returns what to say.
pub fn boot_move(disk: &Disk, start: Option<Start>, note: Note) -> Result<String, String> {
    let any = Region { start: 0, size: 0, gone: vec![] };
    let other = match start {
        Some(_) => match scan(disk, &Place::Beside(any), &with_esp(disk, false, |root, _| Ok(gone_noted(root)))?).0 {
            Scan::None => return Err(format!("The other system’s start-up file was not found. {BY_HAND}")),
            found => found,
        },
        None => Scan::None,
    };
    let menu = if start.is_some() { menu_program()? } else { vec![] };
    let (outcome, said) = with_esp(disk, true, |root, esp| {
        with_efivars(|vars| match (&other, start) {
            (Scan::Named(o), Some(asked)) => crate::bootmove::choose(root, vars, esp, &menu, &o.loader, &o.name, asked == Start::MacOs)
                .map(|(a, said)| (Some(Outcome { other: o.name.clone(), asked, kept: a.kept, unread: false, old: false }), said)),
            (Scan::Unclear(on, old), Some(asked)) => crate::bootmove::choose_unread(root, vars, esp, &menu, on, *old, asked == Start::MacOs)
                .map(|said| (Some(Outcome { other: on.clone(), asked, kept: true, unread: true, old: *old }), said)),
            _ => crate::bootmove::move_back(root, vars, esp).map(|said| (None, said)),
        })
        .ok_or("this PC did not start in UEFI mode".to_string())?
    })?;
    said.iter().for_each(|l| note(l));
    Ok(match outcome {
        Some(o) => crate::model::start_text(&o, &vendor_name()),
        None => "Done. This drive can start macOS by itself again, and your PC may start macOS first.".into(),
    })
}

/// What the installation deleted, as it noted it on our boot partition.
const GONE_FILE: &str = "gone.txt";

fn gone_noted(root: &Path) -> Gone {
    fs::read_to_string(root.join("anathema").join(GONE_FILE)).map(|t| Gone::from_text(&t)).unwrap_or_default()
}

fn vendor_name() -> String {
    ["sys_vendor", "board_vendor"].iter().filter_map(|f| fs::read_to_string(format!("/sys/class/dmi/id/{f}")).ok()).map(|v| v.trim().to_string()).find(|v| crate::model::boot_menu_key(v).is_some()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A system with nothing but the removable path is named and offered, and the menu of an installation never is.
    #[test]
    fn a_system_at_the_removable_path_only_is_named() {
        let linux = vec!["Linux".to_string()];
        assert_eq!(fallback_system(b"MZ some loader", &linux).as_deref(), Some("Linux"));
        assert_eq!(fallback_system(b"MZ some loader", &[]).as_deref(), Some("the system"));
        assert_eq!(fallback_system(b"MZ some loader", &["Windows".into(), "Linux".into()]).as_deref(), Some("the system"));
        assert_eq!(fallback_system(b"MZ some loader", &["macOS (Anathema)".into(), "Linux".into()]).as_deref(), Some("Linux"));
        for not_a_system in [&b""[..], b"text", b"MZ anathema-start-menu 1"] {
            assert_eq!(fallback_system(not_a_system, &linux), None, "{not_a_system:?}");
        }
    }

    #[test]
    fn a_linux_that_starts_in_bios_mode_from_a_gpt_drive_is_not_missed() {
        let e = |kind: &str, name: &str| gpt::Entry { number: 1, kind: kind.into(), unique: [1; 16], first: 2048, last: 4095, attributes: 0, name: name.into() };
        let (bios, linux) = (e("21686148-6449-6E6F-744E-656564454649", ""), e("0FC63DAF-8483-4772-8E79-3D69D8477DE4", ""));
        assert!(starts_in_bios_mode(&[bios.clone(), linux.clone()]));
        assert!(starts_in_bios_mode(&[bios.clone(), linux.clone(), e(ESP_GUID, NAME_ESP)]), "ours beside it changes nothing");
        assert!(!starts_in_bios_mode(&[bios, linux.clone(), e(ESP_GUID, "EFI")]), "it has an EFI partition: that one is searched");
        assert!(!starts_in_bios_mode(&[linux]) && !starts_in_bios_mode(&[]), "a data drive");
    }

    #[test]
    fn a_drive_with_4096_byte_sectors_could_not_be_read_and_is_never_no_system() {
        // a GPT with an EFI partition, everything counted in 4096 bytes
        let mut d = vec![0u8; 64 * 4096];
        (d[450], d[510], d[511]) = (0xee, 0x55, 0xaa);
        d[4096..4104].copy_from_slice(b"EFI PART");
        d[4096 + 72..4096 + 80].copy_from_slice(&2u64.to_le_bytes());
        d[4096 + 80..4096 + 84].copy_from_slice(&128u32.to_le_bytes());
        d[4096 + 84..4096 + 88].copy_from_slice(&128u32.to_le_bytes());
        d[8192..8208].copy_from_slice(&[0x28, 0x73, 0x2a, 0xc1, 0x1f, 0xf8, 0xd2, 0x11, 0xba, 0x4b, 0x00, 0xa0, 0xc9, 0x3e, 0xc9, 0x3b]);
        let path = std::env::temp_dir().join(format!("anathema-4k-{}", std::process::id()));
        fs::write(&path, &d).unwrap();
        let f = File::open(&path).unwrap();
        assert!(gpt::entries_to_look_at(&f, d.len() as u64 / SECTOR).is_empty());
        assert!(gpt::has_4k_table(&f));
        let _ = fs::remove_file(&path);
        // that alone is enough, whatever the drive list says about it
        assert_eq!(without_gpt(d[..512].try_into().ok(), true, false), Looks::Unread);
        // the same bytes on a drive with 512-byte sectors are the middle of its table
        d[4096..4104].fill(0);
        fs::write(&path, &d).unwrap();
        assert!(!gpt::has_4k_table(&File::open(&path).unwrap()));
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn an_mbr_wins_over_the_gpt_it_replaced() {
        let mbr = |kinds: &[u8]| {
            let mut s = [0u8; 512];
            kinds.iter().enumerate().for_each(|(i, k)| s[446 + 16 * i + 4] = *k);
            (s[510], s[511]) = (0x55, 0xaa);
            s
        };
        assert!(mbr_has_replaced_the_gpt(&mbr(&[7, 7])));
        assert!(!mbr_has_replaced_the_gpt(&mbr(&[0xee])), "a GPT drive");
        assert!(!mbr_has_replaced_the_gpt(&mbr(&[0xee, 7])), "a hybrid MBR: the GPT is in use");
        assert!(!mbr_has_replaced_the_gpt(&mbr(&[])) && !mbr_has_replaced_the_gpt(&[0; 512]), "a GPT with no protective MBR");
    }

    #[test]
    fn what_a_drive_without_gpt_entries_counts_as() {
        let mbr = |parts: &[(u8, u8)]| {
            let mut s = [0u8; 512];
            s[440..444].copy_from_slice(&[9, 8, 7, 6]);
            s[510..512].copy_from_slice(&[0x55, 0xaa]);
            for (i, (flag, kind)) in parts.iter().enumerate() {
                let at = 446 + 16 * i;
                (s[at], s[at + 4]) = (*flag, *kind);
                s[at + 8..at + 12].copy_from_slice(&2048u32.to_le_bytes());
                s[at + 12..at + 16].copy_from_slice(&4096u32.to_le_bytes());
            }
            Some(s)
        };
        assert_eq!(without_gpt(mbr(&[(0, 0x07), (0, 0x07)]), true, false), Looks::Nothing, "a data drive");
        assert_eq!(without_gpt(mbr(&[(0x80, 0x07)]), true, false), Looks::Old, "an active partition");
        assert_eq!(without_gpt(mbr(&[(0, 0x07)]), true, true), Looks::Old, "the drive list names a system");
        let Looks::Search(found) = without_gpt(mbr(&[(0x80, 0x07), (0, 0xef)]), true, true) else { panic!("an EFI partition is searched") };
        assert_eq!((found[0].number, found[0].first, found[0].mbr, &found[0].unique[..4]), (2, 2048, true, &[9u8, 8, 7, 6][..]));
        assert_eq!(without_gpt(None, true, false), Looks::Unread, "read errors");
        assert_eq!(without_gpt(Some([0; 512]), false, false), Looks::Nothing, "a blank drive");
        assert_eq!(without_gpt(Some([0; 512]), true, false), Looks::Unread, "not zeros, and no table we know");
        assert_eq!(without_gpt(mbr(&[(0, 0xee)]), true, false), Looks::Unread, "a GPT we could not read");
        assert_eq!(without_gpt(mbr(&[(0, 0xee)]), false, false), Looks::Nothing, "an empty GPT");
    }

    #[test]
    fn a_system_that_starts_in_bios_mode_is_not_overlooked() {
        let mbr = |status: u8, kind: u8| {
            let mut s = vec![0u8; 512];
            (s[446], s[450], s[510], s[511]) = (status, kind, 0x55, 0xaa);
            s
        };
        assert!(mbr_may_start(&mbr(0x80, 7)), "Windows in BIOS mode");
        assert!(mbr_may_start(&mbr(0, 0xef)), "an EFI system partition in an MBR table");
        assert!(!mbr_may_start(&mbr(0, 7)), "a data drive");
        assert!(!mbr_may_start(&vec![0; 512]) && !mbr_may_start(&[]));
    }

    #[test]
    fn a_partition_belongs_to_exactly_one_drive() {
        assert!(slave_is_on("sda3", "sda") && slave_is_on("nvme0n1p3", "nvme0n1") && slave_is_on("vdb12", "vdb"));
        assert!(!slave_is_on("sdaa3", "sda") && !slave_is_on("sda", "sda") && !slave_is_on("nvme0n1p3", "nvme0n2") && !slave_is_on("sdb1", "sda"));
    }

    #[test]
    fn crc32_is_the_standard_one() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
    }

    #[test]
    fn guids_are_stored_in_gpt_byte_order() {
        assert_eq!(guid_bytes(ESP_GUID), [0x28, 0x73, 0x2A, 0xC1, 0x1F, 0xF8, 0xD2, 0x11, 0xBA, 0x4B, 0x00, 0xA0, 0xC9, 0x3E, 0xC9, 0x3B]);
    }

    #[test]
    fn the_layout_is_aligned_and_inside_the_disk() {
        let size = 256u64 * 1000 * 1000 * 1000;
        let sectors = size / 512;
        let l = layout_for(size).unwrap();
        let p = layout_parts(sectors, &l, [[1; 16], [2; 16], [3; 16]], false);
        assert_eq!(p.len(), 3);
        for w in p.windows(2) {
            assert!(w[0].last < w[1].first, "partitions overlap");
        }
        for x in &p {
            assert_eq!(x.first % 2048, 0, "{} is not on a megabyte", x.name);
            assert!(x.last <= sectors - 34);
        }
        assert_eq!((p[0].last - p[0].first + 1) * 512, ESP_SIZE);
        assert_eq!((p[1].last - p[1].first + 1) * 512, l.macos);
        assert!((p[2].last - p[2].first + 1) * 512 >= SCRATCH_SIZE - 4 * MIB, "the build area is as large as promised");
        // finished: two partitions, the same places and ids, their real types
        let f = layout_parts(sectors, &l, [[1; 16], [2; 16], [3; 16]], true);
        assert_eq!(f.len(), 2);
        assert_eq!((f[0].first, f[0].last, f[0].unique), (p[0].first, p[0].last, p[0].unique));
        assert_eq!((f[1].first, f[1].last, f[1].unique), (p[1].first, p[1].last, p[1].unique));
        assert_eq!((f[0].kind, f[1].kind), (ESP_GUID, APFS_GUID));
        assert_ne!(p[0].kind, ESP_GUID, "nothing claims to be bootable before the end");
    }

    #[test]
    fn a_written_table_reads_back_as_valid_gpt() {
        let sectors = 2_000_000u64;
        let l = Layout { esp: 200 * MIB, macos: 400 * MIB, scratch: 0 };
        let parts = layout_parts(sectors, &l, [[1; 16], [2; 16], [3; 16]], false);
        let (front, back) = gpt(sectors, [9; 16], &parts);
        assert_eq!(front.len(), 34 * 512);
        assert_eq!(back.len(), 33 * 512);
        assert_eq!((front[510], front[511], front[450]), (0x55, 0xAA, 0xEE));
        for (h, entries) in [(&front[512..1024], &front[1024..]), (&back[32 * 512..], &back[..32 * 512])] {
            assert_eq!(&h[..8], b"EFI PART");
            let mut copy = h[..92].to_vec();
            let stored = u32::from_le_bytes(copy[16..20].try_into().unwrap());
            copy[16..20].fill(0);
            assert_eq!(crc32(&copy), stored, "header checksum");
            assert_eq!(crc32(entries), u32::from_le_bytes(h[88..92].try_into().unwrap()), "entries checksum");
        }
        // the primary and the backup point at each other
        assert_eq!(u64::from_le_bytes(front[512 + 32..512 + 40].try_into().unwrap()), sectors - 1);
        assert_eq!(u64::from_le_bytes(back[32 * 512 + 32..32 * 512 + 40].try_into().unwrap()), 1);
    }

    // ---- deleting sections, on image files, with the table and the contents read the way the installer reads them

    /// What was done to the drive, in order.
    #[derive(Clone)]
    pub enum Op {
        Write(u64, Vec<u8>),
        Flush,
    }
    thread_local! {
        static JOURNAL: RefCell<Vec<Op>> = const { RefCell::new(vec![]) };
    }
    pub fn journal<T>(f: impl FnOnce(&mut Vec<Op>) -> T) -> T {
        JOURNAL.with_borrow_mut(f)
    }

    const WIN: &str = "EBD0A0A2-B9E5-4433-87C0-68B6B72699C7";
    const LAB_SIZE: u64 = 400 * GIB;
    /// (number in the table, type, attributes, first sector, sectors, signature: where and what)
    type Section = (usize, &'static str, u64, u64, u64, (u64, &'static [u8]));
    const G: u64 = GIB / SECTOR;
    /// A drive with two systems, its table out of order and with a hole, sections that begin on odd sectors, and free
    /// space between: 1 EFI, 2 MSR, 5 NTFS, 3 Windows recovery, 6 BitLocker, 9 ext4, 4 a maker's own section (marked).
    const LAB: [Section; 7] = [
        (1, ESP_GUID, 0, 2048, 204_800, (3, b"MSDOS5.0")),
        (2, "E3C9E316-0B5C-4DB8-817D-F92DF00215AE", 0, 206_848, 32_768, (0, b"")),
        (5, WIN, 0, 239_617, 80 * G, (3, b"NTFS    ")),
        (6, WIN, 0, 239_617 + 80 * G, 90 * G, (3, b"-FVE-FS-")),
        (3, "DE94BBA4-06D1-4D40-A16A-BFD50179D6AC", 0x8000_0000_0000_0001, 180 * G, 2 * G, (3, b"NTFS    ")),
        (9, LINUX_GUID, 0, 190 * G + 7, 140 * G, (1080, b"\x53\xEF")),
        (4, WIN, 1, 380 * G, 2 * G, (3, b"NTFS    ")),
    ];

    /// Windows 11 as its installer lays it out, on a drive with nothing free: every partition on a whole MiB, so that the
    /// place begins exactly where a deleted one did. 3 Windows with BitLocker, 5 a Dev Drive (ReFS), 6 data.
    const WIN11: [Section; 6] = [
        (1, ESP_GUID, 0, 2048, 204_800, (3, b"MSDOS5.0")),
        (2, "E3C9E316-0B5C-4DB8-817D-F92DF00215AE", 0, 206_848, 32_768, (0, b"")),
        (3, WIN, 0, 239_616, 130 * G, (3, b"-FVE-FS-")),
        (4, "DE94BBA4-06D1-4D40-A16A-BFD50179D6AC", 0x8000_0000_0000_0001, 239_616 + 130 * G, G, (3, b"NTFS    ")),
        (5, WIN, 0, 239_616 + 131 * G, 120 * G, (3, b"ReFS\0\0\0\0")),
        (6, WIN, 0, 239_616 + 251 * G, LAB_SIZE / SECTOR - 2048 - 239_616 - 251 * G, (3, b"NTFS    ")),
    ];
    /// OpenCore on the EFI partition, a Mac's container behind it, a Linux, and free space at the end.
    const TAHOE: [Section; 4] = [
        (1, ESP_GUID, 0, 40, 409_600, (3, b"BSD  4.4")),
        (2, APFS_GUID, 0, 409_640, 150 * G, (32, b"NXSB")),
        (3, LINUX_GUID, 0, 409_640 + 150 * G, 60 * G, (1080, b"\x53\xEF")),
        (4, "0657FD6D-A4AB-43C4-84E5-0933C84B4F4F", 0, 409_640 + 210 * G, 8 * G, (4086, b"SWAPSPACE2")),
    ];
    /// Every drive of these tests with what is deleted on it: one replaced, and several that touch, in one go.
    const DRIVES: [(&str, &[Section], &[&[u32]]); 3] = [("lab", &LAB, &[&[5, 6], &[9]]), ("win11", &WIN11, &[&[3], &[5, 6], &[6]]), ("tahoe", &TAHOE, &[&[2], &[3, 4], &[2, 3, 4]])];

    struct Lab {
        path: PathBuf,
        /// done to the image the next time the drives are listed: what changes behind the installer's back
        on_list: RefCell<Option<Box<dyn Fn(&File)>>>,
        on_open: RefCell<Option<Box<dyn Fn(&File)>>>,
    }
    impl Drop for Lab {
        fn drop(&mut self) {
            let _ = fs::remove_file(&self.path);
        }
    }
    impl Lab {
        fn new(name: &str) -> Lab {
            Lab::with(name, &LAB)
        }
        fn with(name: &str, sections: &[Section]) -> Lab {
            let path = std::env::temp_dir().join(format!("anathema-lab-{name}-{}", std::process::id()));
            let lab = Lab { path, on_list: RefCell::default(), on_open: RefCell::default() };
            lab.fill(sections);
            lab
        }
        fn file(&self) -> File {
            OpenOptions::new().read(true).write(true).open(&self.path).unwrap()
        }
        /// The image from nothing: the same bytes every time.
        fn fill(&self, sections: &[Section]) {
            let f = File::create(&self.path).unwrap();
            f.set_len(LAB_SIZE).unwrap();
            let sectors = LAB_SIZE / SECTOR;
            let (mut front, _) = gpt(sectors, [9; 16], &[]);
            front[..440].fill(0xB0); // boot code of another system
            let mut entries = vec![0u8; 128 * 128];
            for (n, kind, attributes, first, count, (at, sig)) in sections {
                let e = &mut entries[(n - 1) * 128..n * 128];
                e[..16].copy_from_slice(&guid_bytes(kind));
                e[16..32].fill(*n as u8);
                e[32..40].copy_from_slice(&first.to_le_bytes());
                e[40..48].copy_from_slice(&(first + count - 1).to_le_bytes());
                e[48..56].copy_from_slice(&attributes.to_le_bytes());
                e[56] = b'A' + *n as u8;
                // something of its own in the first and the last sector and in the middle, and its signature
                for s in [*first, first + 100, first + count / 2, first + count - 1] {
                    f.write_all_at(&[*n as u8 | 0x40; 512], s * SECTOR).unwrap();
                }
                f.write_all_at(sig, first * SECTOR + at).unwrap();
            }
            set_tables(&f, &front[..512], &entries, |_| {}, |_| {});
        }
        fn disk(&self) -> Disk {
            let f = self.file();
            let (table, parts, _) = disks::sections(&f, LAB_SIZE);
            let table_id = disks::table_id(&f, LAB_SIZE).unwrap();
            Disk { id: "sdx".into(), model: "T".into(), serial: "S1".into(), size: LAB_SIZE, bus: Bus::Sata, rotational: false, table, parts, systems: vec![], refusal: None, generation: "5".into(), loader: false, unrecognised: false, table_id, guid: String::new(), usable: disks::usable_range(&f, LAB_SIZE), twin: false, asleep_elsewhere: false, erasing: was_erasing(&f, LAB_SIZE) }
        }
        /// Everything on the image that isn't zero, outside the given stretches: a checksum per 64 KiB.
        fn all_but(&self, except: &[(u64, u64)]) -> Vec<(u64, u32)> {
            let f = self.file();
            let (mut at, mut out, mut b) = (0u64, vec![], vec![0u8; 65536]);
            loop {
                let next = unsafe { libc::lseek(f.as_raw_fd(), at as i64, libc::SEEK_DATA) };
                if next < 0 {
                    return out;
                }
                at = next as u64 / 65536 * 65536;
                f.read_exact_at(&mut b, at).unwrap();
                for (from, to) in except {
                    let (lo, hi) = ((*from).clamp(at, at + 65536) - at, (*to).clamp(at, at + 65536) - at);
                    b[lo as usize..hi.max(lo) as usize].fill(0);
                }
                if b.iter().any(|&x| x != 0) {
                    out.push((at, crc32(&b)));
                }
                at += 65536;
            }
        }
        fn table(&self) -> Result<Table, String> {
            read_table(&self.file(), LAB_SIZE / SECTOR)
        }
        /// The whole of prepare as far as it goes without a real drive: up to the partitions' device files.
        fn prepare(&self, disk: &Disk, place: &Place) -> DriveError {
            let layout = place.region().map_or_else(|| layout_for(LAB_SIZE), |r| layout_beside(r.size, None)).unwrap();
            journal(|j| j.clear());
            prepare_on(self, disk, layout, place, &|_, _| true, &|_| {}).err().expect("there are no device files for an image")
        }
    }
    /// Writes both copies of a table from the entries, each header changed by its function and summed up afterwards.
    fn set_tables(f: &File, mbr: &[u8], entries: &[u8], front_change: impl Fn(&mut [u8]), back_change: impl Fn(&mut [u8])) {
        let sectors = LAB_SIZE / SECTOR;
        let (mut front, mut back) = gpt(sectors, [9; 16], &[]);
        front[..512].copy_from_slice(mbr);
        front[1024..].copy_from_slice(entries);
        back[..entries.len()].copy_from_slice(entries);
        for (h, change) in [(&mut front[512..1024], &front_change as &dyn Fn(&mut [u8])), (&mut back[32 * 512..], &back_change)] {
            h[88..92].copy_from_slice(&crc32(entries).to_le_bytes());
            change(h);
            h[16..20].fill(0);
            let sum = crc32(&h[..92]);
            h[16..20].copy_from_slice(&sum.to_le_bytes());
        }
        f.write_all_at(&front, 0).unwrap();
        f.write_all_at(&back, (sectors - 33) * SECTOR).unwrap();
    }
    impl Drives for Lab {
        fn list(&self) -> Vec<Disk> {
            if let Some(f) = self.on_list.take() {
                f(&self.file());
            }
            vec![self.disk()]
        }
        fn open(&self, path: &Path, how: &OpenOptions) -> std::io::Result<File> {
            assert_eq!(path, Path::new("/dev/sdx"));
            if let Some(f) = self.on_open.take() {
                f(&self.file());
            }
            how.open(&self.path)
        }
        fn generation(&self, _: &File) -> Result<String, String> {
            Ok("5".into())
        }
        fn size(&self, _: &File) -> Result<u64, String> {
            Ok(LAB_SIZE)
        }
        fn serial(&self, _: &File, _: &str) -> Result<String, String> {
            Ok("S1".into())
        }
    }
    const TABLES: [(u64, u64); 2] = [(512, 34 * 512), (LAB_SIZE - 33 * 512, LAB_SIZE)];
    fn may_change(disk: &Disk, r: &Region) -> Vec<(u64, u64)> {
        let mut v = TABLES.to_vec();
        v.push((r.start, r.start + r.size));
        v.extend(disk.gone(r).iter().map(|p| (p.start, p.start + p.size)));
        v
    }
    /// Asks the tools people trust, when they are there: ANATHEMA_SGDISK names a sgdisk to use.
    fn trusted_tools_agree(path: &Path) {
        if let Some(sg) = std::env::var_os("ANATHEMA_SGDISK") {
            let o = Command::new(sg).arg("-v").arg(path).output().unwrap();
            let text = String::from_utf8_lossy(&o.stdout).to_string() + &String::from_utf8_lossy(&o.stderr);
            assert!(o.status.success() && text.contains("No problems found"), "{text}");
        }
    }
    /// The list says exactly of the partitions in `gone` that an installation was cut off while deleting them.
    fn says_it_was_cut(d: &Disk, gone: &[u32]) -> bool {
        d.parts.iter().filter(|p| p.given_up).map(|p| p.number).eq(d.parts.iter().map(|p| p.number).filter(|n| gone.contains(n))) && crate::say::cut_off(d).is_some() != gone.is_empty()
    }

    #[test]
    fn deleting_sections_writes_only_where_they_were() {
        for (drive, sections, marks) in DRIVES.iter().flat_map(|(n, s, m)| m.iter().map(move |m| (n, s, m))) {
            let lab = Lab::with(&format!("delete-{drive}-{}", marks.len() * 10 + marks[0] as usize), sections);
            let disk = lab.disk();
            assert_eq!(disk.table, "GPT");
            assert_eq!(disk.parts.iter().filter(|p| p.reserved).map(|p| p.number).collect::<Vec<_>>(), match *drive { "lab" => vec![1, 2, 3, 4], "win11" => vec![1, 2, 4], _ => vec![1] });
            let r = offer::plan(&disk, marks).unwrap();
            let except = may_change(&disk, &r);
            let (before, table) = (lab.all_but(&except), lab.table().unwrap());
            let e = lab.prepare(&disk, &Place::Instead(r.clone()));
            assert!(e.text.contains("did not appear") && e.written, "{e:?}");
            assert!(lab.all_but(&except) == before, "something outside the place changed");
            trusted_tools_agree(&lab.path);
            let after = lab.table().unwrap();
            let stays: Vec<u32> = disk.kept(&r).iter().map(|p| p.number).collect();
            assert!(stays.iter().all(|n| after.raw_entry(*n) == table.raw_entry(*n)));
            assert_eq!(after.used().len(), stays.len() + 3);
            // what the picture of the plan shows is where the partitions really are
            let layout = layout_beside(r.size, None).unwrap();
            let shown: Vec<(u64, u64)> = crate::plan::after(&disk, &Place::Instead(r.clone()), &layout).iter().filter(|p| p.what == crate::plan::What::Macos).map(|p| (p.start, p.size)).collect();
            let made: Vec<(u64, u64)> = [NAME_ESP, NAME_MACOS].iter().map(|n| after.used().into_iter().find(|e| e.name == *n).map(|e| (e.first * SECTOR, (e.last + 1 - e.first) * SECTOR)).unwrap()).collect();
            assert_eq!(shown, made);
            let now = lab.disk();
            assert!(now.stopped_beside() && says_it_was_cut(&now, &[]), "{now:?}");
            // nothing of the markers is left, wherever a deleted partition began
            for p in disk.gone(&r) {
                let mut b = [0u8; 512];
                lab.file().read_exact_at(&mut b, p.start).unwrap();
                assert!(!b.starts_with(b"ANATHEMA"));
            }
            // and "Start over" gives the room back, the sections that were given up stay gone
            erase_unfinished_on(&lab, &now, &|_| {}).unwrap();
            trusted_tools_agree(&lab.path);
            assert!(lab.all_but(&except) == before);
            assert_eq!(lab.table().unwrap().used().len(), stays.len());
            assert!(lab.disk().regions().iter().any(|f| f.gone.is_empty() && f.start == r.start && f.size == r.size));
        }
    }

    #[test]
    fn the_plain_way_never_deletes_and_nothing_goes_that_must_stay() {
        let lab = Lab::new("refuse");
        let disk = lab.disk();
        let all = lab.all_but(&[]);
        let good = offer::plan(&disk, &[9]).unwrap();
        let wrong = [
            Place::Beside(good.clone()),
            Place::Beside(Region { gone: vec![], ..good.clone() }),
            Place::Instead(Region { gone: vec![], ..good.clone() }),
            Place::Instead(Region { gone: vec![9, 4], ..good.clone() }),
            Place::Instead(Region { size: good.size + 2 * GIB, ..good.clone() }),
            Place::Instead(Region { start: good.start - GIB, ..good.clone() }),
            Place::Instead(Region { gone: vec![4], ..good.clone() }),
            Place::Instead(Region { gone: vec![1], start: MIB, size: 170 * GIB }),
        ];
        for place in wrong {
            let e = lab.prepare(&disk, &place);
            assert!(!e.written && lab.all_but(&[]) == all && journal(|j| j.is_empty()), "{place:?}: {e:?}");
        }
    }

    #[test]
    fn a_section_that_looks_empty_is_read_to_the_last_byte_before_it_is_replaced() {
        let mut sections = LAB;
        sections[5].5 = (0, b"");
        // reading a really empty one to its end takes minutes: only when asked for
        for dirt in [Some(true), std::env::var_os("ANATHEMA_SLOW_TESTS").map(|_| false)].into_iter().flatten() {
            let lab = Lab::new(&format!("blank-{dirt}"));
            lab.fill(&sections);
            // `fill` puts something in every section: take it out again, but for one byte where the first look doesn't read
            let (first, count) = (sections[5].3, sections[5].4);
            for s in [first, first + 100, first + count / 2, first + count - 1] {
                lab.file().write_all_at(&[0; 512], s * SECTOR).unwrap();
            }
            if dirt {
                lab.file().write_all_at(&[1], first * SECTOR + 3 * GIB + 12345).unwrap();
            }
            let disk = lab.disk();
            let r = disk.regions().into_iter().find(|r| r.gone == [9]).expect("it looks empty");
            assert_eq!((r.start % MIB, r.size % MIB), (0, 0));
            let (all, except) = (lab.all_but(&[]), may_change(&disk, &r));
            let before = lab.all_but(&except);
            let e = lab.prepare(&disk, &Place::Beside(r));
            if dirt {
                assert!(!e.written && e.text.contains("is not: there is something 3 GB into it"), "{e:?}");
                assert!(lab.all_but(&[]) == all && journal(|j| j.is_empty()));
            } else {
                assert!(e.text.contains("did not appear") && lab.disk().stopped_beside(), "{e:?}");
                assert!(lab.all_but(&except) == before);
            }
        }
    }

    #[test]
    fn a_drive_that_changed_since_the_plan_is_not_written_to() {
        type Change = fn(&File);
        // one entry's attribute; the name of one that stays; the section to go now holds something else; the back copy;
        // sector 0; nothing but a byte in a header's reserved part
        let changes: [(&str, Change); 5] = [
            ("another table", |f| {
                let mut s = LAB;
                s[5].4 -= 2048;
                let mut entries = vec![0u8; 128 * 128];
                f.read_exact_at(&mut entries, 1024).unwrap();
                entries[8 * 128 + 40..8 * 128 + 48].copy_from_slice(&(s[5].3 + s[5].4 - 1).to_le_bytes());
                let mut mbr = [0u8; 512];
                f.read_exact_at(&mut mbr, 0).unwrap();
                set_tables(f, &mbr, &entries, |_| {}, |_| {});
            }),
            ("another name", |f| {
                let mut entries = vec![0u8; 128 * 128];
                f.read_exact_at(&mut entries, 1024).unwrap();
                entries[58] = b'x';
                let mut mbr = [0u8; 512];
                f.read_exact_at(&mut mbr, 0).unwrap();
                set_tables(f, &mbr, &entries, |_| {}, |_| {});
            }),
            ("sector 0", |f| f.write_all_at(&[1], 10).unwrap()),
            ("the back copy", |f| f.write_all_at(&[1], LAB_SIZE - 1).unwrap()),
            ("the front copy", |f| f.write_all_at(&[1], 1023).unwrap()),
        ];
        for (name, change) in changes {
            for at_open in [false, true] {
                let lab = Lab::new(&format!("change-{at_open}-{}", name.replace(' ', "-")));
                let disk = lab.disk();
                let place = Place::Instead(offer::plan(&disk, &[9]).unwrap());
                change(&lab.file());
                let all = lab.all_but(&[]);
                lab.fill(&LAB);
                *(if at_open { &lab.on_open } else { &lab.on_list }).borrow_mut() = Some(Box::new(change));
                let e = lab.prepare(&disk, &place);
                assert!(!e.written && e.text.contains("changed since the plan was made"), "{name}: {e:?}");
                assert!(lab.all_but(&[]) == all && journal(|j| j.is_empty()), "{name}");
            }
        }
        // what is in a section is part of the plan too: the person gave up an ext4, not this
        let lab = Lab::new("change-contents");
        let disk = lab.disk();
        let place = Place::Instead(offer::plan(&disk, &[9]).unwrap());
        *lab.on_list.borrow_mut() = Some(Box::new(|f| f.write_all_at(b"-FVE-FS-", (190 * G + 7) * SECTOR + 3).unwrap()));
        let e = lab.prepare(&disk, &place);
        assert!(!e.written && journal(|j| j.is_empty()), "{e:?}");
    }

    #[test]
    fn a_damaged_or_odd_table_is_never_written_to() {
        type Odd = Box<dyn Fn(&File, &[u8], &mut Vec<u8>)>;
        let entry = |n: usize, at: usize, v: u64| -> Odd {
            Box::new(move |f, mbr, e| {
                e[(n - 1) * 128 + at..(n - 1) * 128 + at + 8].copy_from_slice(&v.to_le_bytes());
                set_tables(f, mbr, e, |_| {}, |_| {});
            })
        };
        let both = |change: fn(&mut [u8])| -> Odd { Box::new(move |f, mbr, e| set_tables(f, mbr, e, change, change)) };
        let raw = |at: u64, v: u8| -> Odd { Box::new(move |f, _, _| f.write_all_at(&[v], at).unwrap()) };
        let last = LAB_SIZE / SECTOR - 1;
        let cases: Vec<(&str, Odd)> = vec![
            ("front header does not add up", raw(512 + 56, 1)),
            ("back header does not add up", raw(last * SECTOR + 56, 1)),
            ("front entries do not add up", raw(1024 + 9 * 128 + 60, 1)),
            ("back entries do not add up", raw((last - 32) * SECTOR + 60, 1)),
            ("front header gone", Box::new(|f, _, _| f.write_all_at(&[0; 512], 512).unwrap())),
            ("back header gone", Box::new(move |f, _, _| f.write_all_at(&[0; 512], last * SECTOR).unwrap())),
            ("back copy gone, as on a drive cloned to a larger one", Box::new(move |f, _, _| f.write_all_at(&[0; 33 * 512], (last - 32) * SECTOR).unwrap())),
            ("no protective MBR", raw(510, 0)),
            ("no protective entry", raw(446 + 4, 0)),
            ("a protective entry that begins elsewhere", raw(446 + 8, 2)),
            ("two protective entries", raw(446 + 16 + 4, 0xEE)),
            ("hybrid MBR", raw(446 + 16 + 4, 0x07)),
            ("hybrid MBR in the last slot", raw(446 + 48 + 4, 0x83)),
            ("two partitions overlap", entry(3, 32, 100 * G)),
            ("one inside another", entry(4, 32, 200 * G)),
            ("a partition past the end", entry(4, 40, last)),
            ("a partition over the table", entry(1, 32, 20)),
            ("a partition that ends before it begins", entry(4, 40, 379 * G)),
            ("a partition with an endless end", entry(4, 40, u64::MAX)),
            ("another entry size", both(|h| h[84..88].copy_from_slice(&256u32.to_le_bytes()))),
            ("fewer entries", both(|h| h[80..84].copy_from_slice(&64u32.to_le_bytes()))),
            ("another header size", both(|h| h[12..16].copy_from_slice(&512u32.to_le_bytes()))),
            ("usable range over the table", both(|h| h[40..48].copy_from_slice(&3u64.to_le_bytes()))),
            ("usable range past the end", both(|h| h[48..56].copy_from_slice(&(LAB_SIZE / SECTOR).to_le_bytes()))),
            ("the copies have other drive ids", Box::new(|f, m, e| set_tables(f, m, e, |h| h[56] = 1, |_| {}))),
            ("the copies have other ranges", Box::new(|f, m, e| set_tables(f, m, e, |h| h[40..48].copy_from_slice(&2048u64.to_le_bytes()), |_| {}))),
            ("the front copy says it is somewhere else", Box::new(|f, m, e| set_tables(f, m, e, |h| h[24..32].copy_from_slice(&5u64.to_le_bytes()), |_| {}))),
            ("the front entries are somewhere else", Box::new(|f, m, e| set_tables(f, m, e, |h| h[72..80].copy_from_slice(&40u64.to_le_bytes()), |_| {}))),
            ("the copies differ in a partition of somebody's", Box::new(move |f, m, e| {
                set_tables(f, m, e, |_| {}, |_| {});
                let mut front = vec![0; 34 * 512];
                f.read_exact_at(&mut front, 0).unwrap();
                e[8 * 128 + 56] = b'Z';
                set_tables(f, m, e, |_| {}, |_| {});
                f.write_all_at(&front, 0).unwrap();
            })),
        ];
        for (name, change) in cases {
            let lab = Lab::new("odd");
            let good = lab.disk();
            let place = Place::Instead(offer::plan(&good, &[9]).unwrap());
            let f = lab.file();
            let (mut mbr, mut entries) = ([0u8; 512], vec![0u8; 128 * 128]);
            f.read_exact_at(&mut mbr, 0).unwrap();
            f.read_exact_at(&mut entries, 1024).unwrap();
            change(&f, &mbr, &mut entries);
            let (odd, all) = (lab.disk(), lab.all_but(&[]));
            assert_ne!(odd.table, "GPT", "{name}: not told apart");
            assert!(odd.regions().is_empty() && [5, 6, 9].iter().all(|n| offer::plan(&odd, &[*n]) == Err(offer::NoPlan::Refused)), "{name}");
            // with the plan of before, and with a list that wrongly calls the table good
            for d in [good.clone(), Disk { table: "GPT".into(), ..odd.clone() }] {
                let e = lab.prepare(&d, &place);
                assert!(!e.written, "{name}: {e:?}");
            }
            assert!(read_table_repairing(&f, LAB_SIZE / SECTOR).is_err(), "{name}");
            assert!(lab.all_but(&[]) == all && journal(|j| j.is_empty()), "{name}: something was written");
        }
    }

    /// The power goes after every single write, in the middle of every one, and with what was not flushed yet lost. In each
    /// state what stays is untouched, and the drive can be installed to again, or "Start over" cleans it up, or (a table
    /// torn in half) nothing touches it any more.
    #[test]
    fn a_power_cut_after_any_write_leaves_a_drive_that_can_be_dealt_with() {
        let mut seen = std::collections::BTreeMap::<&str, usize>::new();
        for (which, sections, marks) in DRIVES.iter().flat_map(|(n, s, m)| m.iter().map(move |m| (format!("{n} {m:?}"), *s, m))) {
            let lab = Lab::with(&format!("cut-{}", which.replace([' ', '[', ']', ','], "-")), sections);
            let disk = lab.disk();
            let r = offer::plan(&disk, marks).unwrap();
            let except = may_change(&disk, &r);
            let (before, table) = (lab.all_but(&except), lab.table().unwrap());
            lab.prepare(&disk, &Place::Instead(r.clone()));
            let ops = journal(std::mem::take);
            assert!(ops.len() > 20 && matches!(ops[ops.len() - 1], Op::Flush));
            let put = |op: &Op, how: &str| {
                if let Op::Write(at, b) = op {
                    let half = b.len() / 1024 * 512;
                    let (from, to) = match how {
                        "torn" => (0, half),
                        "torn the other way" => (half, b.len()),
                        _ => (0, b.len()),
                    };
                    lab.file().write_all_at(&b[from..to], *at + from as u64).unwrap();
                }
            };
            for k in 0..=ops.len() {
                for how in ["whole", "torn", "torn the other way", "only the last"] {
                    let Some(now) = ops[..k].last() else { continue };
                    if how != "whole" && matches!(now, Op::Flush) {
                        continue;
                    }
                    lab.fill(sections);
                    // on the drive for certain is what was flushed; the rest may be, in any order
                    let flushed = ops[..k].iter().rposition(|o| matches!(o, Op::Flush)).map_or(0, |i| i + 1);
                    let sure = if how == "only the last" { flushed.min(k - 1) } else { k - 1 };
                    ops[..sure].iter().for_each(|o| put(o, "whole"));
                    put(now, how);
                    let name = format!("place {which}, write {k} of {}, {how}", ops.len());
                    assert!(lab.all_but(&except) == before, "{name}: something that stays changed");
                    let d = lab.disk();
                    let others = |t: &Table| disk.kept(&r).iter().all(|p| t.raw_entry(p.number) == table.raw_entry(p.number));
                    if d.table != "GPT" {
                        // refused, and left as it is
                        *seen.entry("refused").or_default() += 1;
                        assert_eq!(how, "torn the other way", "{name}: only a table written from its end is beyond us");
                        let all = lab.all_but(&[]);
                        assert!(d.regions().is_empty() && !d.stopped_beside(), "{name}");
                        assert!(!lab.prepare(&disk, &Place::Instead(r.clone())).written && !erase_unfinished_on(&lab, &d, &|_| {}).unwrap_err().written, "{name}");
                        assert!(lab.all_but(&[]) == all, "{name}");
                    } else if d.stopped_beside() {
                        *seen.entry("start over").or_default() += 1;
                        erase_unfinished_on(&lab, &d, &|_| {}).unwrap_or_else(|e| panic!("{name}: {e:?}"));
                        let t = lab.table().unwrap();
                        assert!(others(&t) && t.used().len() == disk.parts.len() - r.gone.len(), "{name}");
                        assert!(says_it_was_cut(&lab.disk(), &[]), "{name}");
                        trusted_tools_agree(&lab.path);
                    } else {
                        *seen.entry("again").or_default() += 1;
                        let (mut front, mut back) = (vec![0; 34 * 512], vec![0; 33 * 512]);
                        lab.file().read_exact_at(&mut front, 0).unwrap();
                        lab.file().read_exact_at(&mut back, LAB_SIZE - 33 * 512).unwrap();
                        let t = Table::parse_repairable(&front, &back, LAB_SIZE / SECTOR).unwrap();
                        assert!(t.raw() == table.raw(), "{name}: still the old table");
                        // as soon as anything of a partition is gone, the drive says so itself
                        let zeroed = ops[..k].iter().any(|o| matches!(o, Op::Write(_, b) if b.iter().all(|&x| x == 0)));
                        assert!(!zeroed || says_it_was_cut(&d, &r.gone), "{name}: nobody would know why the partition is empty");
                        assert_eq!(offer::plan(&d, &r.gone).as_ref(), Ok(&r), "{name}: the same can be chosen again");
                        assert!(lab.prepare(&d, &Place::Instead(r.clone())).text.contains("did not appear"), "{name}");
                        assert!(others(&lab.table().unwrap()) && lab.disk().stopped_beside(), "{name}");
                    }
                    assert!(lab.all_but(&except) == before, "{name}: something that stays changed afterwards");
                }
            }
        }
        println!("{seen:?}");
        assert!(seen["again"] > 400 && seen["start over"] >= 24 && seen.get("refused").is_none_or(|n| *n <= 16), "{seen:?}");
    }

    /// The whole drive is being erased and the power goes: in every state the drive says so, or is what it was, or holds an
    /// unfinished installation. The same choice can be made again.
    #[test]
    fn a_power_cut_while_erasing_a_drive_is_said_by_the_drive() {
        let mut seen = [0; 3];
        for (name, sections) in [("lab", &LAB[..]), ("win11", &WIN11[..])] {
            let lab = Lab::with(&format!("erase-{name}"), sections);
            let disk = lab.disk();
            let before = lab.all_but(&[]);
            assert!(lab.prepare(&disk, &Place::Whole).text.contains("did not appear"));
            assert!(!lab.disk().erasing && lab.disk().is_unfinished(), "{:?}", lab.disk());
            let ops = journal(std::mem::take);
            for k in 0..=ops.len() {
                for half in [false, true] {
                    lab.fill(sections);
                    for (i, o) in ops[..k].iter().enumerate() {
                        if let Op::Write(at, b) = o {
                            let n = if half && i + 1 == k { b.len() / 1024 * 512 } else { b.len() };
                            lab.file().write_all_at(&b[..n], *at).unwrap();
                        }
                    }
                    let mut d = lab.disk();
                    // as `list` has it
                    d.erasing &= disks::still_erasing(&d);
                    if lab.all_but(&[]) == before {
                        seen[0] += 1;
                    } else if d.is_unfinished() {
                        seen[1] += 1;
                        erase_unfinished_on(&lab, &d, &|_| {}).unwrap();
                        assert!(!lab.disk().erasing && lab.disk().parts.is_empty());
                    } else {
                        seen[2] += 1;
                        assert!(d.erasing && d.regions().is_empty() && offer::offered(&d, &Place::Whole), "{name}, write {k}, {half}: {d:?}");
                        assert!(lab.prepare(&d, &Place::Whole).text.contains("did not appear") && lab.disk().is_unfinished());
                    }
                }
            }
        }
        assert!(seen.iter().all(|n| *n > 1), "{seen:?}");
    }

    #[test]
    fn a_table_that_leaves_less_usable_gives_a_smaller_place() {
        let lab = Lab::with("range", &TAHOE);
        let (mut mbr, mut entries) = ([0u8; 512], vec![0u8; 128 * 128]);
        lab.file().read_exact_at(&mut mbr, 0).unwrap();
        lab.file().read_exact_at(&mut entries, 1024).unwrap();
        let last = 380 * G - 1;
        set_tables(&lab.file(), &mbr, &entries, |h| h[48..56].copy_from_slice(&last.to_le_bytes()), |h| h[48..56].copy_from_slice(&last.to_le_bytes()));
        let disk = lab.disk();
        let r = disk.regions().remove(0);
        assert_eq!(r.start + r.size, 380 * GIB);
        let e = lab.prepare(&disk, &Place::Beside(r));
        assert!(e.text.contains("did not appear") && lab.disk().stopped_beside(), "{e:?}");
    }

    /// 128 partitions: there is a place, but no room for it in the table until three are deleted.
    #[test]
    fn a_full_table_is_refused_until_three_go() {
        let names: Vec<Section> = (1..=128).map(|n| (n, WIN, 0, 2048 + (n as u64 - 1) * 2 * G, 2 * G, (3u64, b"NTFS    " as &[u8]))).collect();
        let lab = Lab::with("full", &names);
        let disk = lab.disk();
        assert_eq!((disk.parts.len(), disk.table.as_str()), (128, "GPT"));
        assert!(disk.regions().is_empty());
        assert_eq!(offer::plan(&disk, &[127, 128]), Err(offer::NoPlan::Refused));
        let r = offer::plan(&disk, &[126, 127, 128]).unwrap();
        let except = may_change(&disk, &r);
        let before = lab.all_but(&except);
        let e = lab.prepare(&disk, &Place::Instead(r));
        assert!(e.text.contains("did not appear") && lab.all_but(&except) == before, "{e:?}");
        assert_eq!(lab.table().unwrap().used().len(), 128);
    }

    /// A drive with 4096-byte sectors has its table elsewhere: it is never taken for one that can be changed. (`list` refuses
    /// such a drive before that.)
    #[test]
    fn a_table_for_large_sectors_is_not_usable() {
        let lab = Lab::new("4k");
        let f = File::create(&lab.path).unwrap();
        f.set_len(LAB_SIZE).unwrap();
        let (front, _) = gpt(LAB_SIZE / 4096, [9; 16], &[]);
        f.write_all_at(&front[..512], 0).unwrap();
        f.write_all_at(&front[512..1024], 4096).unwrap();
        let d = lab.disk();
        assert!(d.table != "GPT" && d.regions().is_empty(), "{}", d.table);
    }

    #[test]
    fn what_changes_at_the_ends_of_a_partition_that_stays_is_noticed() {
        let lab = Lab::new("edges");
        let disk = lab.disk();
        let stays: Vec<&Part> = disk.parts.iter().filter(|p| p.number != 9).collect();
        let before = edges(&lab.file(), &stays);
        assert!(before == edges(&lab.file(), &stays) && before.iter().all(|e| e.is_some()));
        lab.file().write_all_at(&[1], stays[2].start + stays[2].size - 1).unwrap();
        assert!(before != edges(&lab.file(), &stays));
    }

    // ---- another drive gets the name at the worst moment. Image files stand in for the drives

    use std::cell::RefCell;
    use std::collections::HashMap;
    use std::os::unix::fs::MetadataExt;

    const SIZE: u64 = 200 * GIB;

    struct Bench {
        dir: PathBuf,
        /// what the kernel says about the drive that is open: by the image, not by its name
        who: RefCell<HashMap<u64, (String, u64, String)>>,
        listed: Vec<Disk>,
        /// the other drive takes the name between the look at the list and the opening
        swap_at_open: bool,
        /// every write to the drive fails
        read_only: bool,
    }
    impl Drop for Bench {
        fn drop(&mut self) {
            for f in ["sdx", "other", "gone"] {
                let _ = fs::remove_file(self.dir.join(f));
            }
            let _ = fs::remove_dir(&self.dir);
        }
    }
    impl Bench {
        /// `sdx` is the chosen drive, `other` the one that differs from it as given.
        fn new(name: &str, disk: &Disk, other: (&str, u64, &str)) -> Bench {
            let dir = std::env::temp_dir().join(format!("anathema-swap-{name}-{}", std::process::id()));
            fs::create_dir_all(&dir).unwrap();
            let b = Bench { dir, who: RefCell::default(), listed: vec![disk.clone()], swap_at_open: false, read_only: false };
            b.image("sdx", (&disk.generation, disk.size, &disk.serial));
            b.image("other", other);
            b
        }
        fn image(&self, name: &str, (generation, size, serial): (&str, u64, &str)) {
            let f = File::create(self.dir.join(name)).unwrap();
            f.set_len(size).unwrap();
            let l = small();
            let sectors = size / SECTOR;
            let (front, back) = gpt(sectors, [9; 16], &layout_parts(sectors, &l, UNIQUE, false));
            f.write_all_at(&front, 0).unwrap();
            f.write_all_at(&back, (sectors - 33) * SECTOR).unwrap();
            f.write_all_at(b"somebody's files", 900 * MIB).unwrap();
            self.who.borrow_mut().insert(f.metadata().unwrap().ino(), (generation.into(), size, serial.into()));
        }
        fn swap(&self) {
            fs::rename(self.dir.join("sdx"), self.dir.join("gone")).unwrap();
            fs::rename(self.dir.join("other"), self.dir.join("sdx")).unwrap();
        }
        /// Everything that was put on the image, and whether anything was added to it.
        fn state(&self, name: &str) -> (Vec<u8>, Vec<u8>, u64) {
            let f = File::open(self.dir.join(name)).unwrap();
            let m = f.metadata().unwrap();
            let (mut front, mut back) = (vec![0; MIB as usize], vec![0; MIB as usize]);
            f.read_exact_at(&mut front, 0).unwrap();
            f.read_exact_at(&mut back, m.len() - MIB).unwrap();
            (front, back, m.blocks())
        }
    }
    impl Drives for Bench {
        fn list(&self) -> Vec<Disk> {
            self.listed.clone()
        }
        fn open(&self, path: &Path, how: &OpenOptions) -> std::io::Result<File> {
            assert_eq!(path, Path::new("/dev/sdx"));
            if self.swap_at_open {
                self.swap();
            }
            if self.read_only { File::open(self.dir.join("sdx")) } else { how.open(self.dir.join("sdx")) }
        }
        fn generation(&self, dev: &File) -> Result<String, String> {
            Ok(self.who.borrow()[&dev.metadata().unwrap().ino()].0.clone())
        }
        fn size(&self, dev: &File) -> Result<u64, String> {
            Ok(self.who.borrow()[&dev.metadata().unwrap().ino()].1)
        }
        fn serial(&self, dev: &File, _generation: &str) -> Result<String, String> {
            Ok(self.who.borrow()[&dev.metadata().unwrap().ino()].2.clone())
        }
    }

    const UNIQUE: [[u8; 16]; 3] = [[1; 16], [2; 16], [3; 16]];
    fn small() -> Layout {
        Layout { esp: 200 * MIB, macos: 400 * MIB, scratch: 0 }
    }
    fn chosen() -> Disk {
        Disk { id: "sdx".into(), model: "T".into(), serial: "S1".into(), size: SIZE, bus: Bus::Sata, rotational: false, table: "GPT".into(), parts: vec![], systems: vec![], refusal: None, generation: "5".into(), loader: false, unrecognised: false, table_id: 0, guid: String::new(), usable: None, twin: false, asleep_elsewhere: false, erasing: false }
    }
    /// The same drive plugged in again, one that only has the same serial number, and one that only has another size.
    const OTHERS: [(&str, (&str, u64, &str)); 3] = [("again", ("6", SIZE, "S1")), ("serial", ("5", SIZE, "S2")), ("size", ("5", SIZE + GIB, "S1"))];

    #[test]
    fn a_drive_swapped_between_the_check_and_the_opening_is_not_written_to() {
        for (name, other) in OTHERS {
            let disk = chosen();
            let mut b = Bench::new(&format!("open-{name}"), &disk, other);
            b.swap_at_open = true;
            let (mine, theirs) = (b.state("sdx"), b.state("other"));
            let e = prepare_on(&b, &disk, small(), &Place::Whole, &|_, _| true, &|_| {}).err().expect(name);
            assert!(e.text.contains("not the drive that was chosen") && !e.written, "{name}: {e:?}");
            assert!(b.state("gone") == mine && b.state("sdx") == theirs, "{name}: something was written");
        }
    }

    /// The table of a drive that holds one partition of somebody's and, as asked, our three behind it: in the first copy
    /// and in the second.
    fn table_beside(b: &Bench, disk: &Disk, region: &Region, ours: (bool, bool)) {
        let sectors = SIZE / SECTOR;
        let copy = |with_ours: bool| {
            let p = &disk.parts[0];
            let mut parts = vec![GptPart { kind: LINUX_GUID, unique: [7; 16], first: p.start / SECTOR, last: (p.start + p.size) / SECTOR - 1, name: "somebody's" }];
            if with_ours {
                parts.extend(layout_in(region.start / SECTOR, (region.start + region.size) / SECTOR - 1, &small(), UNIQUE, false));
            }
            gpt(sectors, [9; 16], &parts)
        };
        let f = OpenOptions::new().write(true).open(b.dir.join("sdx")).unwrap();
        f.write_all_at(&copy(ours.0).0, 0).unwrap();
        f.write_all_at(&copy(ours.1).1, (sectors - 33) * SECTOR).unwrap();
    }

    #[test]
    fn a_failed_start_says_whether_the_drive_may_have_been_written_to() {
        let mut disk = chosen();
        disk.parts = vec![Part { number: 1, start: MIB, size: GIB, kind: "Linux filesystem".into(), name: "somebody's".into(), fs: String::new(), label: String::new(), reserved: false, replaceable: true, blank: false, pending: false, windows: false, asleep: false, given_up: false }];
        let region = disk.regions().remove(0);
        let beside = Place::Beside(region.clone());
        let other = ("6", SIZE, "S1");
        // what is asked for, how the drive is, whether it may have been written to, and whether it really was
        type Arrange<'a> = &'a dyn Fn(&mut Bench);
        let cases: [(&str, &Place, Arrange, bool, bool); 6] = [
            ("gone", &Place::Whole, &|b| b.listed.clear(), false, false),
            ("busy", &Place::Whole, &|b| b.listed[0].refusal = Some(Refusal::InUse), false, false),
            ("first write fails", &Place::Whole, &|b| b.read_only = true, true, false),
            ("room taken", &beside, &|b| table_beside(b, &disk, &region, (true, true)), false, false),
            ("room taken, backup table mended", &beside, &|b| table_beside(b, &disk, &region, (true, false)), true, true),
            ("partitions added, then no device", &beside, &|b| table_beside(b, &disk, &region, (false, false)), true, true),
        ];
        for (name, place, arrange, may, did) in cases {
            let mut b = Bench::new(&format!("may-{}", name.replace(' ', "-")), &disk, other);
            arrange(&mut b);
            let mut disk = disk.clone();
            disk.table_id = disks::table_id(&File::open(b.dir.join("sdx")).unwrap(), SIZE).unwrap();
            b.listed.iter_mut().for_each(|d| d.table_id = disk.table_id);
            let before = b.state("sdx");
            let e = prepare_on(&b, &disk, small(), place, &|_, _| true, &|_| {}).err().expect(name);
            assert_eq!((e.written, b.state("sdx") != before), (may, did), "{name}: {e:?}");
        }
    }

    #[test]
    fn an_error_that_says_nothing_about_it_counts_as_written() {
        assert!(DriveError::from("x").written && DriveError::from("x".to_string()).written);
        assert!(!DriveError::nothing_written("x").written);
    }

    #[test]
    fn start_over_does_not_write_to_a_drive_that_took_the_name() {
        for (name, other) in OTHERS {
            let part = |number: u32, name: &str, kind: &str| Part { number, start: number as u64 * GIB, size: GIB, kind: kind.into(), name: name.into(), fs: String::new(), label: String::new(), reserved: false, replaceable: true, blank: false, pending: false, windows: false, asleep: false, given_up: false };
            let mut disk = chosen();
            disk.parts = vec![part(1, NAME_ESP, "Linux filesystem"), part(2, NAME_MACOS, "Linux filesystem"), part(3, NAME_BUILD, "Encrypted Linux")];
            assert!(disk.is_unfinished());
            let mut b = Bench::new(&format!("over-{name}"), &disk, other);
            b.swap_at_open = true;
            let (mine, theirs) = (b.state("sdx"), b.state("other"));
            let e = erase_unfinished_on(&b, &disk, &|_| {}).expect_err(name);
            assert!(e.text.contains("not the drive that was chosen") && !e.written, "{name}: {e:?}");
            assert!(b.state("gone") == mine && b.state("sdx") == theirs, "{name}: something was written");
        }
    }

    #[test]
    fn a_start_over_that_fails_at_its_first_write_counts_as_written() {
        let part = |number: u32, name: &str, kind: &str| Part { number, start: number as u64 * GIB, size: GIB, kind: kind.into(), name: name.into(), fs: String::new(), label: String::new(), reserved: false, replaceable: true, blank: false, pending: false, windows: false, asleep: false, given_up: false };
        let mut disk = chosen();
        disk.parts = vec![part(1, NAME_ESP, "Linux filesystem"), part(2, NAME_MACOS, "Linux filesystem"), part(3, NAME_BUILD, "Encrypted Linux")];
        let mut b = Bench::new("over-read-only", &disk, ("6", SIZE, "S1"));
        b.read_only = true;
        let e = erase_unfinished_on(&b, &disk, &|_| {}).unwrap_err();
        assert!(e.written && e.text.starts_with("erasing"), "{e:?}");
    }

    #[test]
    fn a_drive_swapped_between_building_and_finishing_is_not_written_to() {
        // the other drive has a table with the same ids, as a copy of the drive would: only the kernel's answer differs
        let target = |disk: &Disk| Target { disk: disk.clone(), layout: small(), work: "/nonexistent".into(), esp_dev: "/nonexistent/1".into(), macos_dev: "/nonexistent/2".into(), place: Place::Whole, numbers: [1, 2, 3], unique: UNIQUE };
        for (name, other) in OTHERS {
            for ok in [true, false] {
                let disk = chosen();
                let b = Bench::new(&format!("finish-{name}-{ok}"), &disk, other);
                let (mine, theirs) = (b.state("sdx"), b.state("other"));
                b.swap();
                let e = finish_on(&b, &target(&disk), ok, &|_| {}).expect_err(name);
                assert!(e.contains("the drive changed while it was being installed to"), "{name}: {e}");
                assert!(b.state("gone") == mine && b.state("sdx") == theirs, "{name}: something was written");
            }
        }
        // and the drive that stayed is accepted
        let disk = chosen();
        let b = Bench::new("finish-same", &disk, ("6", SIZE, "S1"));
        assert_eq!(finish_on(&b, &target(&disk), false, &|_| {}), Ok(()));
    }

    #[test]
    fn a_partition_of_another_drive_is_not_handed_to_a_tool() {
        let disk = chosen();
        let b = Bench::new("part", &disk, ("6", SIZE, "S1"));
        let read = || { let mut o = OpenOptions::new(); o.read(true); o };
        assert!(open_partition(&b, Path::new("/dev/sdx"), &disk, &read()).is_ok());
        b.swap();
        assert!(open_partition(&b, Path::new("/dev/sdx"), &disk, &read()).is_err());
    }
}
