//! What the tests on real block devices (`windows_device.rs`, `linux_device.rs`) share: a small installer image, a
//! made-up copy of macOS, and the comparison of what is on a drive with what should be there.

use anathema_flash::disks::Disk;
use anathema_flash::event::{Event, Failure, Sink};
use anathema_flash::flow::{self, Env, WriteRequest};
use anathema_flash::safety::{self, Picked, Policy};
use anathema_mediapack::{gpt, Manifest, HEAD};
use sha2::{Digest, Sha256};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

/// 2 GiB: just over the smallest drive the writer offers.
pub const DRIVE: u64 = 2 << 30;

/// Not captured by the test harness, so every step shows in the CI log.
pub fn say(t: impl AsRef<str>) {
    let _ = writeln!(std::io::stderr(), "[device] {}", t.as_ref());
}

/// A skip counts as a failure where CI says the test has to run.
pub fn skip(why: &str) {
    assert!(std::env::var("ANATHEMA_DEVICE_TESTS").as_deref() != Ok("required"), "required here, but {why}");
    say(format!("SKIPPED: {why}"));
}

fn noise(seed: u64, len: usize) -> Vec<u8> {
    let mut x = seed.wrapping_mul(0x9E3779B97F4A7C15) | 1;
    (0..len)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x >> 24) as u8
        })
        .collect()
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

pub struct Files {
    pub image: PathBuf,
    pub img: Vec<u8>,
    pub sha: String,
    pub manifest: Manifest,
    pub pack: PathBuf,
    pack_bytes: Vec<u8>,
}

/// One partition and both copies of the table, as tools/m27/gui/image/mkimage.py writes it. The length is whole sectors
/// but not whole 4096 bytes, and more than two chunks.
fn installer_image() -> Vec<u8> {
    let len: usize = (9 << 20) + 512;
    let part = 1usize << 20..8 << 20;
    let sectors = len as u64 / 512;
    let mut img = vec![0u8; len];
    img[part.clone()].copy_from_slice(&noise(3, part.len()));
    let mut entries = vec![0u8; 128 * 128];
    entries[..16].copy_from_slice(&[0x28, 0x73, 0x2A, 0xC1, 0x1F, 0xF8, 0xD2, 0x11, 0xBA, 0x4B, 0, 0xA0, 0xC9, 0x3E, 0xC9, 0x3B]);
    entries[16..32].fill(7);
    entries[32..40].copy_from_slice(&(part.start as u64 / 512).to_le_bytes());
    entries[40..48].copy_from_slice(&(part.end as u64 / 512 - 1).to_le_bytes());
    let header = |at: u64, other: u64, first_entry: u64| {
        let mut h = vec![0u8; 512];
        h[..8].copy_from_slice(b"EFI PART");
        h[8..12].copy_from_slice(&0x10000u32.to_le_bytes());
        h[12..16].copy_from_slice(&92u32.to_le_bytes());
        for (o, v) in [(24, at), (32, other), (40, 34), (48, sectors - 34), (72, first_entry)] {
            h[o..o + 8].copy_from_slice(&u64::to_le_bytes(v));
        }
        h[56..72].fill(5);
        h[80..84].copy_from_slice(&128u32.to_le_bytes());
        h[84..88].copy_from_slice(&128u32.to_le_bytes());
        h[88..92].copy_from_slice(&gpt::crc32(&entries).to_le_bytes());
        let c = gpt::crc32(&h[..92]);
        h[16..20].copy_from_slice(&c.to_le_bytes());
        h
    };
    img[450] = 0xEE;
    img[454..458].copy_from_slice(&1u32.to_le_bytes());
    img[458..462].copy_from_slice(&((sectors - 1) as u32).to_le_bytes());
    img[510..512].copy_from_slice(&[0x55, 0xAA]);
    img[512..1024].copy_from_slice(&header(1, sectors - 1, 2));
    img[1024..gpt::FRONT].copy_from_slice(&entries);
    img[len - gpt::BACK..len - 512].copy_from_slice(&entries);
    img[len - 512..].copy_from_slice(&header(sectors - 1, 1, sectors - 33));
    img
}

impl Files {
    pub fn in_dir(dir: &Path) -> Files {
        let img = installer_image();
        let image = dir.join("image.img");
        std::fs::write(&image, &img).unwrap();
        // blocks that are not whole units, and one larger than a chunk of the writer
        let data = [noise(1, 70_001), noise(2, 4097), noise(4, 5 << 20)];
        let mut text = "build 26C62\nproduct 001-1\n".to_string();
        for (i, d) in data.iter().enumerate() {
            text += &format!("file {} plain 4096 f{i} https://invalid.invalid/f{i}\nblock 0 {} {}\n", d.len(), d.len(), hex(&Sha256::digest(d)));
        }
        let manifest = Manifest::parse(&text).unwrap();
        let mut pack_bytes = vec![0u8; manifest.pack_len as usize];
        pack_bytes[..HEAD].copy_from_slice(&manifest.head());
        for (b, d) in manifest.blocks.iter().zip(&data) {
            pack_bytes[b.at as usize..][..d.len()].copy_from_slice(d);
        }
        let pack = dir.join("macos.pack");
        std::fs::write(&pack, &pack_bytes).unwrap();
        Files { sha: hex(&Sha256::digest(&img)), image, img, manifest, pack, pack_bytes }
    }

    /// The whole flow of the program for the drive `d` of `env`'s listing, as picked and confirmed by a person.
    pub fn write(&self, env: &Env, d: &Disk, copy: bool, on: &mut (dyn FnMut(&Event) + Send)) -> (Result<(), Failure>, Vec<Event>) {
        let all = (env.list)().unwrap();
        let confirm = safety::confirm_text(&all, d);
        let req = WriteRequest { image: &self.image, sha256: &self.sha, picked: Picked::of(d), confirm: &confirm, policy: Policy { allow_fixed: false, image_len: self.img.len() as u64 } };
        let mut events = Vec::new();
        let result = {
            let mut sink = |e: Event| {
                on(&e);
                match &e {
                    Event::Step { id, title } => say(format!("  step {id}: {title}")),
                    Event::Log(t) | Event::Warn(t) => say(format!("  log: {t}")),
                    _ => {}
                }
                events.push(e);
            };
            let out: &mut dyn Sink = &mut sink;
            if copy {
                flow::write_disk_macos(env, &req, self.manifest.clone(), &self.pack, out)
            } else {
                flow::write_disk(env, &req, out)
            }
        };
        say(match &result {
            Ok(()) => "  result: written".to_string(),
            Err(f) => format!("  result: {} - {}", f.code, f.text),
        });
        (result, events)
    }

    fn check_moved_table(&self, f: &mut std::fs::File, size: u64, now: &[u8]) {
        let last = size / 512 - 1;
        let sealed = |h: &[u8]| {
            let mut c = h[..92].to_vec();
            c[16..20].fill(0);
            gpt::crc32(&c) == u32::from_le_bytes(h[16..20].try_into().unwrap())
        };
        let u64_at = |h: &[u8], at: usize| u64::from_le_bytes(h[at..at + 8].try_into().unwrap());
        let (is, was) = (&now[512..1024], &self.img[512..1024]);
        assert!(sealed(is), "the first header does not add up");
        assert_eq!((u64_at(is, 32), u64_at(is, 48)), (last, last - 33));
        let others = |h: &[u8]| [&h[..16], &h[20..32], &h[40..48], &h[56..]].concat();
        assert!(others(is) == others(was), "the first header changed in more than the place of the second table");
        let back = read_at(f, size, size - gpt::BACK as u64, gpt::BACK);
        let h = &back[gpt::BACK - 512..];
        assert!(sealed(h), "the header at the end does not add up");
        assert_eq!((u64_at(h, 24), u64_at(h, 32)), (last, 1));
        assert!(back[..gpt::BACK - 512] == self.img[1024..gpt::FRONT], "the entries at the end differ");
    }

    /// The drive at `path` (raw, `size` bytes) holds the image, and with `copy` the pack and both tables.
    pub fn check(&self, path: &str, size: u64, copy: bool) {
        let mut f = std::fs::File::open(path).unwrap();
        let len = self.img.len();
        if !copy {
            let now = read_at(&mut f, size, 0, len);
            let changed: Vec<usize> = (0..len.div_ceil(512)).filter(|i| now[i * 512..len.min(i * 512 + 512)] != self.img[i * 512..len.min(i * 512 + 512)]).collect();
            // Once told to look again, Windows moves the second table of an image smaller than its drive to the drive's end
            // and says so in the first header. Only that header may differ, only in those fields, and both must add up.
            if cfg!(windows) && changed == [1] {
                self.check_moved_table(&mut f, size, &now);
                say("  Windows moved the second partition table to the end of the drive; every other byte is the image's");
                return;
            }
            assert!(changed.is_empty(), "the drive does not begin with the image: sectors {:?}", &changed[..changed.len().min(40)]);
            return;
        }
        let start = gpt::pack_start(len as u64);
        let front = read_at(&mut f, size, 0, gpt::FRONT);
        let (at, plen) = gpt::find_pack(&front).expect("no pack partition in the table");
        assert_eq!((at, plen), (start, self.manifest.pack_len));
        let unique: [u8; 16] = front[1024 + 128 + 16..1024 + 128 + 32].try_into().unwrap();
        let (want_front, want_back) = gpt::with_pack(&self.img[..gpt::FRONT], size, start, plen, unique).unwrap();
        assert!(front == want_front, "the partition table at the start differs");
        assert!(read_at(&mut f, size, size - gpt::BACK as u64, gpt::BACK) == want_back, "the partition table at the end differs");
        assert!(read_at(&mut f, size, gpt::FRONT as u64, len - gpt::FRONT) == self.img[gpt::FRONT..], "the image differs");
        assert!(read_at(&mut f, size, start, HEAD) == self.manifest.head(), "the head of the pack differs");
        for b in &self.manifest.blocks {
            assert!(read_at(&mut f, size, start + b.at, b.len as usize) == self.pack_bytes[b.at as usize..][..b.len as usize], "a block of the pack differs");
        }
    }
}

/// Raw drives are read in whole units.
pub fn read_at(f: &mut std::fs::File, size: u64, off: u64, len: usize) -> Vec<u8> {
    let start = off / 4096 * 4096;
    let end = (off + len as u64).next_multiple_of(4096).min(size);
    let mut buf = vec![0u8; (end - start) as usize];
    f.seek(SeekFrom::Start(start)).unwrap();
    buf.chunks_mut(4 << 20).for_each(|c| f.read_exact(c).unwrap());
    buf[(off - start) as usize..][..len].to_vec()
}

pub fn logged(events: &[Event], part: &str) -> bool {
    events.iter().any(|e| matches!(e, Event::Log(t) if t.contains(part)))
}

pub fn changed_nothing(events: &[Event]) -> bool {
    !events.iter().any(|e| matches!(e, Event::Step { id: "write", .. }))
}

pub fn assert_written(r: &(Result<(), Failure>, Vec<Event>), copy: bool) {
    assert_eq!(r.0, Ok(()));
    assert!(logged(&r.1, "read back identical"));
    assert_eq!(logged(&r.1, "carries a copy of macOS"), copy);
    assert_eq!(r.1.last(), Some(&Event::Done));
}
