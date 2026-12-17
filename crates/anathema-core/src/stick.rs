//! `write-stick`: GPT with an ESP (FAT32) and the APFS container, written to a disk or an image file, then read
//! back. The partition table goes on last, so a stick that was interrupted never looks bootable and no operating
//! system mounts anything while the data is being written.

use crate::disks::{self, Disk};
use crate::{ev, fail, Args};
use anathema_setup::fat32;
use anyhow::{Context, Result};
use flate2::Crc;
use sha2::{Digest, Sha256};
use std::sync::mpsc::{channel, sync_channel};
use std::thread;
use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

const SECTOR: u64 = 512;
const MIB: u64 = 1 << 20;
const ESP_START: u64 = MIB;
const ESP_BYTES: u64 = 200 * MIB;
const APFS_START: u64 = ESP_START + ESP_BYTES;
const CHUNK: usize = 4 << 20;
const VERIFY_HINT: &str = "The USB drive didn't save the data correctly. Try a different drive or USB port.";

// mixed-endian on-disk form of the type GUIDs
const ESP_TYPE: [u8; 16] = [0x28, 0x73, 0x2A, 0xC1, 0x1F, 0xF8, 0xD2, 0x11, 0xBA, 0x4B, 0x00, 0xA0, 0xC9, 0x3E, 0xC9, 0x3B];
const APFS_TYPE: [u8; 16] = [0xEF, 0x57, 0x34, 0x7C, 0x00, 0x00, 0xAA, 0x11, 0xAA, 0x11, 0x00, 0x30, 0x65, 0x43, 0xEC, 0xAC];

fn guid() -> Result<[u8; 16]> {
    let mut g = [0u8; 16];
    getrandom::getrandom(&mut g).map_err(|e| anyhow::anyhow!("random: {e}"))?;
    g[7] = (g[7] & 0x0F) | 0x40;
    g[8] = (g[8] & 0x3F) | 0x80;
    Ok(g)
}

fn crc32(b: &[u8]) -> u32 {
    let mut c = Crc::new();
    c.update(b);
    c.sum()
}

/// The sectors of the protective MBR and both GPT copies for a disk of `sectors`, as (lba, bytes).
fn gpt(sectors: u64, apfs_bytes: u64) -> Result<Vec<(u64, Vec<u8>)>> {
    let last = sectors - 1;
    let mut entries = vec![0u8; 128 * 128];
    for (i, (ty, start, bytes, name)) in
        [(ESP_TYPE, ESP_START, ESP_BYTES, "ESP"), (APFS_TYPE, APFS_START, apfs_bytes, "Anathema")].into_iter().enumerate()
    {
        let e = &mut entries[i * 128..(i + 1) * 128];
        e[0..16].copy_from_slice(&ty);
        e[16..32].copy_from_slice(&guid()?);
        e[32..40].copy_from_slice(&(start / SECTOR).to_le_bytes());
        e[40..48].copy_from_slice(&((start + bytes) / SECTOR - 1).to_le_bytes());
        for (j, u) in name.encode_utf16().enumerate() {
            e[56 + j * 2..58 + j * 2].copy_from_slice(&u.to_le_bytes());
        }
    }
    let disk_guid = guid()?;
    let header = |me: u64, other: u64, table: u64| {
        let mut h = vec![0u8; 512];
        h[0..8].copy_from_slice(b"EFI PART");
        h[8..12].copy_from_slice(&0x0001_0000u32.to_le_bytes());
        h[12..16].copy_from_slice(&92u32.to_le_bytes());
        h[24..32].copy_from_slice(&me.to_le_bytes());
        h[32..40].copy_from_slice(&other.to_le_bytes());
        h[40..48].copy_from_slice(&34u64.to_le_bytes());
        h[48..56].copy_from_slice(&(last - 33).to_le_bytes());
        h[56..72].copy_from_slice(&disk_guid);
        h[72..80].copy_from_slice(&table.to_le_bytes());
        h[80..84].copy_from_slice(&128u32.to_le_bytes());
        h[84..88].copy_from_slice(&128u32.to_le_bytes());
        h[88..92].copy_from_slice(&crc32(&entries).to_le_bytes());
        let c = crc32(&h[..92]);
        h[16..20].copy_from_slice(&c.to_le_bytes());
        h
    };
    let mut mbr = vec![0u8; 512];
    mbr[446..462].copy_from_slice(&[0, 0, 2, 0, 0xEE, 0xFF, 0xFF, 0xFF, 1, 0, 0, 0, 0, 0, 0, 0]);
    mbr[458..462].copy_from_slice(&(last.min(u32::MAX as u64) as u32).to_le_bytes());
    mbr[510] = 0x55;
    mbr[511] = 0xAA;
    Ok(vec![
        (last - 32, entries.clone()),
        (last, header(last, 1, last - 32)),
        (0, mbr),
        (2, entries.clone()),
        (1, header(1, last, 2)),
    ])
}

/// Reads a file without following a symlink. The writer is elevated and the folder is the user's: a link there
/// could otherwise put any file on the machine onto the drive.
fn read_regular(p: &Path) -> Result<Vec<u8>> {
    let mut o = OpenOptions::new();
    o.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // non blocking, so that a pipe swapped in after the folder was listed cannot hang the writer
        o.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let mut f = o.open(p).with_context(|| format!("opening {}", p.display()))?;
    anyhow::ensure!(f.metadata()?.is_file(), "{} is not a regular file", p.display());
    let mut data = Vec::new();
    f.read_to_end(&mut data).with_context(|| format!("reading {}", p.display()))?;
    Ok(data)
}

/// Every file under `dir`, as ("EFI/BOOT/BOOTX64.EFI", bytes).
fn esp_files(dir: &Path) -> Result<Vec<(String, Vec<u8>)>> {
    fn walk(root: &Path, dir: &Path, out: &mut Vec<(String, Vec<u8>)>) -> Result<()> {
        let kind = std::fs::symlink_metadata(dir).with_context(|| format!("reading {}", dir.display()))?.file_type();
        anyhow::ensure!(kind.is_dir(), "{} is not a folder", dir.display());
        for e in std::fs::read_dir(dir).with_context(|| format!("reading {}", dir.display()))? {
            let p = e?.path();
            let kind = std::fs::symlink_metadata(&p)?.file_type();
            if kind.is_dir() {
                walk(root, &p, out)?;
            } else {
                anyhow::ensure!(kind.is_file(), "{} is not a regular file", p.display());
                let rel = p.strip_prefix(root)?.components().map(|c| c.as_os_str().to_string_lossy()).collect::<Vec<_>>().join("/");
                out.push((rel, read_regular(&p)?));
            }
        }
        Ok(())
    }
    let mut out = Vec::new();
    walk(dir, dir, &mut out)?;
    out.sort();
    // the loader goes in the directory first
    out.sort_by_key(|(p, _)| p != "EFI/BOOT/BOOTX64.EFI");
    Ok(out)
}

enum Target {
    Image(PathBuf),
    Disk(Disk),
}

fn pick(a: &Args, need: u64) -> Result<(Target, u64)> {
    let id = a.need("disk")?;
    if a.need("confirm")? != id {
        return fail("confirm", "--confirm does not repeat the disk id", "pass the same id to --disk and --confirm");
    }
    if let Some(p) = id.strip_prefix("image:") {
        let p = PathBuf::from(p);
        // a device node is never an "image"
        if p.starts_with("/dev") || p.to_string_lossy().starts_with("\\\\") {
            return fail("disk", "image: takes a plain file, not a device", "use the disk id from `disks`");
        }
        return Ok((Target::Image(p), need));
    }
    let Some(d) = disks::list()?.into_iter().find(|d| d.id == id) else {
        return fail("disk", format!("there is no disk {id}"), "run `anathema-core disks`");
    };
    if d.system {
        return fail("system-disk", format!("{id} holds the running system"), "pick another disk");
    }
    if !d.removable && !a.flag("allow-fixed") {
        return fail("fixed-disk", format!("{id} is not removable"), "turn on the advanced option to write fixed disks");
    }
    if d.size < need {
        return fail("too-small", format!("{id} holds {} bytes, the stick needs {need}", d.size), "use a stick of 32 GB or more");
    }
    let size = d.size / SECTOR * SECTOR;
    Ok((Target::Disk(d), size))
}

/// Reads until `buf` is full or the file ends.
fn read_full(r: &mut impl Read, buf: &mut [u8]) -> std::io::Result<usize> {
    let mut n = 0;
    while n < buf.len() {
        match r.read(&mut buf[n..])? {
            0 => break,
            k => n += k,
        }
    }
    Ok(n)
}

/// How many bytes of the container to write: the used prefix named by `apfs.used`, rounded up to a whole MiB. The
/// whole container when the text is missing, unparsable, zero or larger than the container.
fn used_len(text: Option<&str>, apfs_bytes: u64) -> u64 {
    match text.and_then(|t| t.trim().parse::<u64>().ok()) {
        Some(n) if n > 0 && n <= apfs_bytes => (n.div_ceil(MIB) * MIB).min(apfs_bytes),
        _ => apfs_bytes,
    }
}

/// True when `apfs.img` starts with an APFS container superblock for exactly `apfs_bytes`.
fn is_container(head: &[u8], apfs_bytes: u64) -> bool {
    head.len() >= 48
        && &head[32..36] == b"NXSB"
        && u64::from_le_bytes(head[40..48].try_into().unwrap()).checked_mul(4096) == Some(apfs_bytes)
}

/// True when the file holds data at or after `at`. Only checked on Linux (the stick is built there); elsewhere the
/// magic and size check on the header has to do.
fn data_at_or_after(f: &File, at: u64) -> bool {
    #[cfg(target_os = "linux")]
    {
        use std::os::fd::AsRawFd;
        extern "C" {
            fn lseek(fd: i32, off: i64, whence: i32) -> i64;
        }
        // SEEK_DATA is 3; -1 with ENXIO means there is no data from `at` to the end
        let r = unsafe { lseek(f.as_raw_fd(), at as i64, 3) };
        !(r == -1 && std::io::Error::last_os_error().raw_os_error() == Some(6))
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (f, at);
        false
    }
}

/// Buffers in flight between the thread that moves bytes and the one that hashes them.
const HASH_DEPTH: usize = 2;

/// SHA-256 of the buffers `io` hands over, computed on its own thread so that hashing overlaps
/// the disk instead of alternating with it. `io` gets an empty buffer of `CHUNK` bytes, and
/// returns it through `take` with the number of bytes to hash. Buffers are hashed in the order
/// they are returned.
fn hashed(io: impl FnOnce(&mut dyn FnMut() -> Vec<u8>, &mut dyn FnMut(Vec<u8>, usize)) -> Result<()>) -> Result<[u8; 32]> {
    let (full_tx, full_rx) = sync_channel::<(Vec<u8>, usize)>(HASH_DEPTH);
    let (free_tx, free_rx) = channel::<Vec<u8>>();
    for _ in 0..HASH_DEPTH + 1 {
        let _ = free_tx.send(vec![0u8; CHUNK]);
    }
    thread::scope(|s| {
        let hasher = s.spawn(move || {
            let mut h = Sha256::new();
            for (buf, n) in full_rx {
                h.update(&buf[..n]);
                // nobody waits for the last buffers
                let _ = free_tx.send(buf);
            }
            <[u8; 32]>::from(h.finalize())
        });
        // both channels only fail if the hasher has panicked, which `join` reports
        let mut next = || free_rx.recv().unwrap_or_else(|_| vec![0u8; CHUNK]);
        let mut take = |buf: Vec<u8>, n: usize| {
            let _ = full_tx.send((buf, n));
        };
        let result = io(&mut next, &mut take);
        drop(full_tx);
        let digest = hasher.join().map_err(|_| anyhow::anyhow!("the hashing thread failed"))?;
        result.map(|()| digest)
    })
}

pub fn run(a: &Args) -> Result<()> {
    // Checked first, so a wrong confirmation is reported even before `build` has run.
    if a.need("confirm")? != a.need("disk")? {
        return fail("confirm", "--confirm does not repeat the disk id", "pass the same id to --disk and --confirm");
    }
    let out = PathBuf::from(a.need("out")?);
    let apfs = out.join("apfs.img");
    let mut src = File::open(&apfs).with_context(|| format!("opening {} (run `build` first)", apfs.display()))?;
    let apfs_bytes = src.metadata()?.len();
    anyhow::ensure!(apfs_bytes % MIB == 0, "{} is not a whole number of MiB", apfs.display());
    // the writer allocates linearly, so only the prefix named by `build` holds data. Anything that does not add up
    // falls back to writing the whole container
    let mut write_len = used_len(std::fs::read_to_string(out.join("apfs.used")).ok().as_deref(), apfs_bytes);
    if write_len < apfs_bytes {
        let mut head = [0u8; 4096];
        let ok = read_full(&mut src, &mut head).map(|n| is_container(&head[..n], apfs_bytes)).unwrap_or(false);
        src.seek(SeekFrom::Start(0))?;
        if !ok {
            write_len = apfs_bytes;
        } else if data_at_or_after(&src, write_len) {
            ev::warn(format!("{} holds data past the used prefix, writing the whole container", apfs.display()));
            write_len = apfs_bytes;
        }
    }
    let files = esp_files(&out.join("esp"))?;
    anyhow::ensure!(files.iter().any(|(p, _)| p == "anathema/xargs.txt"), "the ESP tree in {} is incomplete", out.display());
    let specs: Vec<fat32::FileSpec> = files.iter().map(|(p, d)| fat32::FileSpec { path: p, data: d }).collect();
    let esp = fat32::build(ESP_BYTES / SECTOR, (ESP_START / SECTOR) as u32, "ESP", &specs).map_err(|e| anyhow::anyhow!(e))?;

    let need = APFS_START + apfs_bytes + MIB;
    let (target, size) = pick(a, need)?;
    ev::log(format!("writing {:.1} of {:.1} GB of the container, the rest is free space", write_len as f64 / 1e9, apfs_bytes as f64 / 1e9));
    let table = gpt(size / SECTOR, apfs_bytes)?;

    ev::step("write", "Writing the stick");
    let (mut dev, is_image) = match &target {
        Target::Image(p) => {
            let f = OpenOptions::new().read(true).write(true).create(true).truncate(true).open(p)?;
            // zero chunks are skipped below: on NTFS that only saves space in a sparse file
            anathema_media::sparse::mark(&f).with_context(|| format!("marking {} sparse", p.display()))?;
            f.set_len(size)?;
            (f, true)
        }
        Target::Disk(d) => {
            disks::release(d)?;
            let f = OpenOptions::new().read(true).write(true).open(&d.path).or_else(|e| {
                fail("admin", format!("cannot open {}: {e}", d.path), "writing a disk needs administrator rights")
            })?;
            (f, false)
        }
    };
    let put = |dev: &mut File, at: u64, data: &[u8]| -> Result<()> {
        dev.seek(SeekFrom::Start(at))?;
        dev.write_all(data).with_context(|| format!("writing at byte {at}"))
    };

    // wipe any old table first, so an interrupted write leaves a blank disk
    let zero = vec![0u8; MIB as usize];
    put(&mut dev, 0, &zero)?;
    put(&mut dev, size - MIB, &zero)?;
    // the whole ESP, zeroed between the structures
    let mut esp_hash = Sha256::new();
    let mut esp_img = vec![0u8; ESP_BYTES as usize];
    for r in &esp {
        let at = (r.sector * SECTOR) as usize;
        esp_img[at..at + r.data.len()].copy_from_slice(&r.data);
    }
    esp_hash.update(&esp_img);
    for (i, c) in esp_img.chunks(CHUNK).enumerate() {
        put(&mut dev, ESP_START + (i * CHUNK) as u64, c)?;
    }
    // the container. A new image file is already zero, so zero chunks are skipped there
    let (mut done, mut prog) = (0u64, ev::Progress::new("bytes"));
    let apfs_hash = hashed(|next, take| {
        while done < write_len {
            let mut buf = next();
            let n = read_full(&mut src, &mut buf)?;
            if n == 0 {
                break;
            }
            let n = n.min((write_len - done) as usize);
            if !(is_image && buf[..n].iter().all(|&b| b == 0)) {
                put(&mut dev, APFS_START + done, &buf[..n])?;
            }
            take(buf, n);
            done += n as u64;
            prog.at(done, write_len);
        }
        Ok(())
    })?;
    anyhow::ensure!(done == write_len, "{} changed while being written", apfs.display());
    dev.sync_all()?;
    for (lba, data) in &table {
        put(&mut dev, lba * SECTOR, data)?;
    }
    dev.sync_all()?;

    ev::step("verify", "Reading the stick back");
    drop_cache(&dev);
    let mut check = |at: u64, len: u64, want: [u8; 32], what: &str, progress: bool| -> Result<()> {
        let (mut done, mut prog) = (0u64, ev::Progress::new("bytes"));
        dev.seek(SeekFrom::Start(at))?;
        let got = hashed(|next, take| {
            while done < len {
                let n = (len - done).min(CHUNK as u64) as usize;
                let mut buf = next();
                dev.read_exact(&mut buf[..n])?;
                take(buf, n);
                done += n as u64;
                if progress {
                    prog.at(done, len);
                }
            }
            Ok(())
        })?;
        if got != want {
            return fail("verify", format!("{what} reads back differently: the stick is faulty or was removed"), VERIFY_HINT);
        }
        Ok(())
    };
    check(ESP_START, ESP_BYTES, esp_hash.finalize().into(), "the EFI partition", false)?;
    check(APFS_START, write_len, apfs_hash, "the macOS volume", true)?;
    for (lba, data) in &table {
        check(lba * SECTOR, data.len() as u64, Sha256::digest(data).into(), "the partition table", false)?;
    }
    if !is_image {
        reread_table(&dev);
    }
    ev::log(format!("stick written and verified: {size} bytes"));
    ev::emit(serde_json::json!({"event": "next", "steps": NEXT_STEPS}));
    Ok(())
}

/// What a front end tells the user once the stick is ready, in plain words.
const NEXT_STEPS: [&str; 5] = [
    "On the PC you want to use, open the firmware setup (Del or F2 at startup). Turn on UEFI boot, turn off Secure Boot and CSM, and set the SATA mode to AHCI (Intel RAID mode also works).",
    "Plug in the USB drive and open the boot menu (F12 on Dell and Lenovo, F11 on MSI and ASRock, F8 on ASUS, F9 on HP). Pick the USB drive.",
    "macOS opens from the USB drive. Log in with your account and the installer opens. It is slow, and Wi-Fi may not work, so use a cable if you can.",
    "Choose where to install. That erases what you choose. Then restart and remove the USB drive.",
    "If it does not start, plug the drive back into this computer, choose Make a report, and post the file in #hardware-reports on the Anathema Discord.",
];

/// Windows keeps showing the old partitions of a disk written raw until something asks it to look again; only after
/// the read back, because Windows may then mount the new ESP and touch it.
fn reread_table(f: &File) {
    #[cfg(windows)]
    {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::System::{Ioctl::IOCTL_DISK_UPDATE_PROPERTIES, IO::DeviceIoControl};
        let mut n = 0u32;
        let ok = unsafe {
            DeviceIoControl(f.as_raw_handle() as _, IOCTL_DISK_UPDATE_PROPERTIES, std::ptr::null(), 0, std::ptr::null_mut(), 0, &mut n, std::ptr::null_mut())
        };
        if ok == 0 {
            ev::warn(format!("Windows was not told about the new partitions: {}", std::io::Error::last_os_error()));
        }
    }
    #[cfg(not(windows))]
    let _ = f;
}

/// Makes the read back come from the device rather than the page cache.
fn drop_cache(f: &File) {
    #[cfg(target_os = "linux")]
    {
        use std::os::fd::AsRawFd;
        extern "C" {
            fn posix_fadvise(fd: i32, offset: i64, len: i64, advice: i32) -> i32;
        }
        // POSIX_FADV_DONTNEED
        unsafe { posix_fadvise(f.as_raw_fd(), 0, 0, 4) };
    }
    #[cfg(not(target_os = "linux"))]
    let _ = f;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hashing_on_a_thread_gives_the_same_digest() {
        let data: Vec<u8> = (0..CHUNK * 5 + 123).map(|i| (i * 7 + i / 251) as u8).collect();
        let got = hashed(|next, take| {
            for c in data.chunks(CHUNK) {
                let mut buf = next();
                buf[..c.len()].copy_from_slice(c);
                take(buf, c.len());
            }
            Ok(())
        })
        .unwrap();
        assert_eq!(got, <[u8; 32]>::from(Sha256::digest(&data)));
        assert!(hashed(|_, _| fail("x", "y", "z")).is_err());
    }

    #[test]
    fn used_len_decision() {
        let total = 64 * MIB;
        assert_eq!(used_len(None, total), total);
        assert_eq!(used_len(Some("abc\n"), total), total);
        assert_eq!(used_len(Some("0\n"), total), total);
        assert_eq!(used_len(Some("-5"), total), total);
        assert_eq!(used_len(Some(&format!("{}\n", total + 1)), total), total);
        assert_eq!(used_len(Some(&format!("{}\n", 10 * MIB + 1)), total), 11 * MIB);
        assert_eq!(used_len(Some(&format!("{}\n", 10 * MIB)), total), 10 * MIB);
        assert_eq!(used_len(Some(&format!("{}", total)), total), total);
    }

    #[test]
    fn container_header_check() {
        let mut h = vec![0u8; 4096];
        h[32..36].copy_from_slice(b"NXSB");
        h[40..48].copy_from_slice(&(64 * MIB / 4096).to_le_bytes());
        assert!(is_container(&h, 64 * MIB));
        assert!(!is_container(&h, 65 * MIB));
        h[32] = b'X';
        assert!(!is_container(&h, 64 * MIB));
        assert!(!is_container(&h[..20], 64 * MIB));
    }

    #[cfg(unix)]
    #[test]
    fn the_esp_folder_is_read_without_following_links() {
        use std::os::unix::fs::symlink;
        let root = std::env::temp_dir().join(format!("anathema-esp-links-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let esp = root.join("esp");
        std::fs::create_dir_all(esp.join("anathema")).unwrap();
        std::fs::write(esp.join("anathema/xargs.txt"), "args").unwrap();
        std::fs::write(root.join("secret"), "secret").unwrap();
        assert_eq!(esp_files(&esp).unwrap(), vec![("anathema/xargs.txt".to_string(), b"args".to_vec())]);

        // a link to a file, to a folder, and the esp folder itself being a link
        let link = esp.join("anathema/leak");
        symlink(root.join("secret"), &link).unwrap();
        assert!(esp_files(&esp).unwrap_err().to_string().contains("not a regular file"));
        assert!(read_regular(&link).is_err(), "the open itself refuses a link");
        std::fs::remove_file(&link).unwrap();
        symlink(&root, &link).unwrap();
        assert!(esp_files(&esp).is_err());
        std::fs::remove_file(&link).unwrap();
        symlink(&esp, root.join("linked")).unwrap();
        assert!(esp_files(&root.join("linked")).is_err());
        // not a file at all
        let _socket = std::os::unix::net::UnixListener::bind(esp.join("s")).unwrap();
        assert!(esp_files(&esp).is_err());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn gpt_headers_checksum() {
        let t = gpt(1 << 22, 100 * MIB).unwrap();
        for (lba, h) in t.iter().filter(|(_, d)| d.starts_with(b"EFI PART")) {
            let mut x = h[..92].to_vec();
            let want = u32::from_le_bytes(x[16..20].try_into().unwrap());
            x[16..20].fill(0);
            assert_eq!(crc32(&x), want, "header at {lba}");
        }
    }
}
