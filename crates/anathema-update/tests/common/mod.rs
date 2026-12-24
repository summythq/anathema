#![allow(dead_code)]
pub mod image;

use anathema_update::blockdev::{Aligned, Dev};
use anathema_update::esp::EspOpener;
use ed25519_dalek::{Signer, SigningKey};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::io::{self, Cursor, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

pub const UUID: &str = "11111111-2222-3333-4444-555555555555";

pub fn key() -> SigningKey {
    SigningKey::from_bytes(&[7u8; 32])
}

pub fn sha_hex(b: &[u8]) -> String {
    Sha256::digest(b).iter().map(|x| format!("{x:02x}")).collect()
}

#[derive(Clone, Default)]
pub struct Mem {
    pub data: Arc<Mutex<Vec<u8>>>,
    pub pos: u64,
}

impl Mem {
    pub fn new(data: Vec<u8>) -> Self {
        Mem { data: Arc::new(Mutex::new(data)), pos: 0 }
    }
    pub fn deep_clone(&self) -> Mem {
        Mem::new(self.data.lock().unwrap().clone())
    }
    pub fn len(&self) -> u64 {
        self.data.lock().unwrap().len() as u64
    }
}

impl Read for Mem {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let d = self.data.lock().unwrap();
        let p = self.pos as usize;
        if p >= d.len() {
            return Ok(0);
        }
        let n = buf.len().min(d.len() - p);
        buf[..n].copy_from_slice(&d[p..p + n]);
        self.pos += n as u64;
        Ok(n)
    }
}
impl Write for Mem {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let mut d = self.data.lock().unwrap();
        let p = self.pos as usize;
        if p + buf.len() > d.len() {
            return Err(io::Error::new(io::ErrorKind::WriteZero, "past end"));
        }
        d[p..p + buf.len()].copy_from_slice(buf);
        self.pos += buf.len() as u64;
        Ok(buf.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
impl Seek for Mem {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let len = self.len();
        self.pos = match to {
            SeekFrom::Start(p) => p,
            SeekFrom::Current(d) => self.pos.checked_add_signed(d).unwrap(),
            SeekFrom::End(d) => len.checked_add_signed(d).unwrap(),
        };
        Ok(self.pos)
    }
}

/// Behaves like a raw disk: every access must be whole sectors at sector offsets. Optionally
/// fails the write whose number (counted across reopens) equals `fail_at`.
pub struct Strict {
    pub inner: Mem,
    pub writes: Arc<AtomicUsize>,
    pub fail_at: Option<usize>,
    pub fail_from: Option<usize>,
    pub log: Log,
    pub watch: Vec<PathBuf>,
}

impl Read for Strict {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let pos = self.inner.pos;
        assert!(pos % 512 == 0 && buf.len() % 512 == 0, "unaligned read {pos} {}", buf.len());
        self.inner.read(buf)
    }
}
impl Write for Strict {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let pos = self.inner.pos;
        assert!(pos % 512 == 0 && buf.len() % 512 == 0, "unaligned write {pos} {}", buf.len());
        let n = self.writes.fetch_add(1, Ordering::SeqCst);
        self.log.lock().unwrap().push(Some(Write1 { at: pos, data: buf.to_vec(), files: self.watch.iter().map(|p| std::fs::read(p).ok()).collect() }));
        if Some(n) == self.fail_at || self.fail_from.is_some_and(|f| n >= f) {
            return Err(io::Error::new(io::ErrorKind::Other, "injected write failure"));
        }
        self.inner.write(buf)
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
impl Seek for Strict {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        self.inner.seek(to)
    }
}

pub struct Write1 {
    pub at: u64,
    pub data: Vec<u8>,
    /// what was in the watched files on the volume at that moment
    pub files: Vec<Option<Vec<u8>>>,
}

/// Every write that arrived, None where all before it had to be on the drive.
pub type Log = Arc<Mutex<Vec<Option<Write1>>>>;

pub struct Opener {
    pub log: Log,
    pub watch: Vec<PathBuf>,
    pub mem: Mem,
    pub writes: Arc<AtomicUsize>,
    pub fail_at: Option<usize>,
    pub fail_from: Option<usize>,
}

impl Opener {
    pub fn new(mem: Mem) -> Self {
        Opener { log: Log::default(), watch: vec![], mem, writes: Arc::new(AtomicUsize::new(0)), fail_at: None, fail_from: None }
    }
}

impl EspOpener for Opener {
    fn settle(&self) -> Result<(), String> {
        self.log.lock().unwrap().push(None);
        Ok(())
    }
    fn open(&self) -> Result<Box<dyn Dev>, String> {
        let len = self.mem.len();
        let s = Strict { inner: self.mem.clone(), writes: self.writes.clone(), fail_at: self.fail_at, fail_from: self.fail_from, log: self.log.clone(), watch: self.watch.clone() };
        Ok(Box::new(Aligned::new(s, Some(len)).map_err(|e| e.to_string())?))
    }
}

/// A FAT32 image (one sector per cluster, so a small image still counts as FAT32).
pub fn make_image(mib: usize, files: &[(&str, &[u8])]) -> Mem {
    make_fat(fatfs::FatType::Fat32, mib, files)
}

pub fn make_fat(kind: fatfs::FatType, mib: usize, files: &[(&str, &[u8])]) -> Mem {
    let mut buf = vec![0u8; mib << 20];
    {
        let mut c = Cursor::new(&mut buf[..]);
        fatfs::format_volume(
            &mut c,
            fatfs::FormatVolumeOptions::new().fat_type(kind).bytes_per_cluster(512),
        )
        .unwrap();
    }
    let mem = Mem::new(buf);
    {
        let fs = fatfs::FileSystem::new(mem.clone(), fatfs::FsOptions::new()).unwrap();
        let root = fs.root_dir();
        for (path, data) in files {
            let mut dir = String::new();
            for part in path.split('/').take(path.split('/').count() - 1) {
                dir = if dir.is_empty() { part.to_string() } else { format!("{dir}/{part}") };
                root.create_dir(&dir).unwrap();
            }
            root.create_file(path).unwrap().write_all(data).unwrap();
        }
        drop(root);
        fs.unmount().unwrap();
    }
    mem
}

/// Enough of a loader to be recognised as ours.
pub fn fake_loader(fill: u8, len: usize) -> Vec<u8> {
    let mut v = b"MZ".to_vec();
    v.extend(anathema_xboot::update::TWO_PLACES.as_bytes());
    v.extend("\\anathema\\xkernel".encode_utf16().flat_map(u16::to_le_bytes));
    v.resize(len, fill);
    v
}

pub fn standard_files() -> Vec<(&'static str, Vec<u8>)> {
    vec![
        ("EFI/BOOT/BOOTX64.EFI", fake_loader(1, 3000)),
        ("anathema/xkc.bin", vec![2u8; 9000]),
        ("anathema/xkernel", vec![3u8; 5000]),
        ("anathema/xargs.txt", format!("-v boot-uuid={UUID} debug=0x100\n").into_bytes()),
    ]
}

pub fn standard_image() -> Mem {
    standard_fat(fatfs::FatType::Fat32)
}

pub fn standard_fat(kind: fatfs::FatType) -> Mem {
    let f = standard_files();
    let refs: Vec<(&str, &[u8])> = f.iter().map(|(p, d)| (*p, d.as_slice())).collect();
    make_fat(kind, if kind == fatfs::FatType::Fat16 { 16 } else { 36 }, &refs)
}

/// path -> contents of every file on the image, directories skipped.
pub fn snapshot(mem: &Mem) -> BTreeMap<String, Vec<u8>> {
    fn walk(dir: &fatfs::Dir<Mem>, prefix: &str, out: &mut BTreeMap<String, Vec<u8>>) {
        for e in dir.iter() {
            let e = e.unwrap();
            let name = e.file_name();
            if name == "." || name == ".." {
                continue;
            }
            let path = if prefix.is_empty() { name.clone() } else { format!("{prefix}/{name}") };
            if e.is_dir() {
                walk(&e.to_dir(), &path, out);
            } else if !image::LOGS.contains(&path.to_ascii_lowercase().as_str()) {
                let mut v = Vec::new();
                e.to_file().read_to_end(&mut v).unwrap();
                out.insert(path.to_ascii_lowercase(), v);
            }
        }
    }
    let fs = fatfs::FileSystem::new(mem.clone(), fatfs::FsOptions::new()).unwrap();
    let mut out = BTreeMap::new();
    walk(&fs.root_dir(), "", &mut out);
    out
}

pub struct Env {
    pub dir: tempfile::TempDir,
}

impl Env {
    pub fn new() -> Env {
        let dir = tempfile::tempdir().unwrap();
        let e = Env { dir };
        std::fs::create_dir_all(e.root().join("Library/Anathema")).unwrap();
        e.write_install(&json!({"format":1,"system":"0.1.0","build":"abc1234","built":"2026-12-14",
            "components":{"loader":"0.1.0","kexts":"0.1.0","kernel":"27.3 (26C5056a)"},
            "previous":null,"updated":null,"extra":{"keep":true}}));
        e
    }
    pub fn root(&self) -> PathBuf {
        self.dir.path().join("root")
    }
    pub fn install_path(&self) -> PathBuf {
        self.root().join("Library/Anathema/install.json")
    }
    pub fn write_install(&self, v: &Value) {
        std::fs::write(self.install_path(), serde_json::to_vec(v).unwrap()).unwrap();
    }
    pub fn install(&self) -> Value {
        serde_json::from_slice(&std::fs::read(self.install_path()).unwrap()).unwrap()
    }
    pub fn status(&self) -> Value {
        serde_json::from_slice(&std::fs::read(self.root().join("Library/Anathema/Updates/status.json")).unwrap()).unwrap()
    }
    pub fn staged(&self, name: &str) -> PathBuf {
        self.dir.path().join("staged").join(name)
    }
}

pub struct UpFile<'a> {
    pub name: &'a str,
    pub target: &'a str,
    pub component: &'a str,
    pub data: Vec<u8>,
}

pub fn standard_update() -> Vec<UpFile<'static>> {
    vec![
        UpFile { name: "BOOTX64.EFI", target: "esp:EFI/BOOT/BOOTX64.EFI", component: "loader", data: fake_loader(11, 4000) },
        UpFile { name: "xkc.bin", target: "esp:anathema/xkc.bin", component: "kexts", data: vec![12u8; 12000] },
        UpFile { name: "xnew.bin", target: "esp:anathema/xnew.bin", component: "other", data: vec![13u8; 700] },
    ]
}

pub fn manifest_json(version: &str, min_from: Option<&str>, files: &[UpFile]) -> Vec<u8> {
    let fl: Vec<Value> = files
        .iter()
        .map(|f| json!({"name":f.name,"target":f.target,"sha256":sha_hex(&f.data),"size":f.data.len(),"component":f.component}))
        .collect();
    let mut m = json!({"format":1,"version":version,"released":"2026-12-15","notes":"test","files":fl});
    if let Some(mf) = min_from {
        m["min_from"] = json!(mf);
    }
    serde_json::to_vec(&m).unwrap()
}

pub fn sign_b64(manifest: &[u8]) -> String {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD.encode(key().sign(manifest).to_bytes()) + "\n"
}

pub fn revoked_json(serial: u64, system: &[&str], app: &[&str]) -> Vec<u8> {
    revoked_all(serial, system, app, &[])
}

pub fn revoked_all(serial: u64, system: &[&str], app: &[&str], drivers: &[&str]) -> Vec<u8> {
    serde_json::to_vec(&json!({"format":1,"kind":"revoked","serial":serial,"revoked":{"system":system,"app":app,"drivers":drivers}})).unwrap()
}

/// A correctly signed list, whatever is in it.
pub fn write_revoked(dir: &Path, list: &[u8]) {
    std::fs::write(dir.join("revoked.json"), list).unwrap();
    std::fs::write(dir.join("revoked.json.sig"), sign_b64(list)).unwrap();
}

pub fn write_update(dir: &Path, manifest: &[u8], files: &[UpFile]) {
    std::fs::create_dir_all(dir).unwrap();
    write_revoked(dir, &revoked_json(1, &[], &[]));
    std::fs::write(dir.join("manifest.json"), manifest).unwrap();
    std::fs::write(dir.join("manifest.json.sig"), sign_b64(manifest)).unwrap();
    for f in files {
        std::fs::write(dir.join(f.name), &f.data).unwrap();
    }
}
