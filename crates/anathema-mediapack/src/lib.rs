//! The optional copy of macOS on the installer's USB drive.
//!
//! The USB writer downloads the parts of Apple's package and of the Kernel Debug Kit that the installer reads and puts
//! them in a second partition of the drive. The installer takes a block from there when it is right, and from the network
//! when it is not. Which blocks, from where, and their SHA-256 are in a [`Manifest`] that is compiled into both programs,
//! so nothing on the drive has to be trusted: a changed block does not match and is not used.
//!
//! A pack is the bytes of that partition (or of the file the writer keeps in its cache): a [`HEAD`] that says which
//! manifest it was made for, written last, then every block at the place the manifest gives it. There is no file system,
//! because Windows, macOS and Linux can all write bytes to a drive but share no file system that takes files this big.

pub mod gpt;

use sha2::{Digest, Sha256};
use std::fs::File;
use std::io;

/// Room for the head; the first block starts here.
pub const FIRST: u64 = 1 << 20;
/// Blocks start on this boundary, which every raw device takes.
pub const ALIGN: u64 = 4096;
/// Length of the head. Without a good one a pack is unfinished.
pub const HEAD: usize = 4096;
/// Largest block a manifest may list (it is held in memory while it is checked).
pub const MAX_BLOCK: u32 = 64 << 20;
const MAGIC: &[u8; 16] = b"ANATHEMA-PACK-1\n";

const EMBEDDED: &str = include_str!("../data/macos.txt");

/// One file the blocks are parts of.
#[derive(Debug, Clone, PartialEq)]
pub struct Source {
    pub name: String,
    pub url: String,
    pub size: u64,
    /// `chunklist <hex>` or `plain <bytes>`: the block layout of the engine's download store for this file
    pub layout: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Block {
    /// index into [`Manifest::files`]
    pub file: usize,
    /// where it is in that file
    pub offset: u64,
    pub len: u32,
    pub sha256: [u8; 32],
    /// where it is in the pack
    pub at: u64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Manifest {
    /// the macOS build, "26C62"
    pub build: String,
    /// Apple's product id in the software update catalog
    pub product: String,
    pub files: Vec<Source>,
    pub blocks: Vec<Block>,
    /// SHA-256 of the manifest's text
    pub id: [u8; 32],
    /// bytes of a whole pack
    pub pack_len: u64,
}

pub fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn unhex(s: &str) -> Option<[u8; 32]> {
    if s.len() != 64 || !s.bytes().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let mut out = [0u8; 32];
    for (i, o) in out.iter_mut().enumerate() {
        *o = u8::from_str_radix(&s[2 * i..2 * i + 2], 16).ok()?;
    }
    Some(out)
}

impl Manifest {
    /// The one this program was built with; None when it was built without (the copy is then not offered or looked for).
    pub fn embedded() -> Option<Manifest> {
        if !EMBEDDED.lines().any(|l| l.starts_with("block ")) {
            return None;
        }
        Some(Manifest::parse(EMBEDDED).expect("the embedded manifest is valid (a test checks it)"))
    }

    /// Lines: `build B`, `product P`, `file SIZE LAYOUT-KIND LAYOUT-VALUE NAME URL`, then the blocks of that file in
    /// order: `block OFFSET LEN SHA256`. `#` starts a comment line.
    pub fn parse(text: &str) -> Result<Manifest, String> {
        let mut m = Manifest { build: String::new(), product: String::new(), files: vec![], blocks: vec![], id: Sha256::digest(text.as_bytes()).into(), pack_len: 0 };
        let mut at = FIRST;
        let mut end = 0u64;
        for (n, line) in text.lines().enumerate() {
            let bad = |why: &str| format!("manifest line {}: {why}", n + 1);
            let w: Vec<&str> = line.split_whitespace().collect();
            match w.as_slice() {
                [] => {}
                [c, ..] if c.starts_with('#') => {}
                ["build", b] => m.build = b.to_string(),
                ["product", p] => m.product = p.to_string(),
                ["file", size, kind, value, name, url] => {
                    if !url.starts_with("https://") && !url.starts_with("http://") {
                        return Err(bad("not a web address"));
                    }
                    if !matches!(*kind, "chunklist" | "plain") {
                        return Err(bad("unknown layout"));
                    }
                    m.files.push(Source { name: name.to_string(), url: url.to_string(), size: size.parse().map_err(|_| bad("bad size"))?, layout: format!("{kind} {value}") });
                    end = 0;
                }
                ["block", offset, len, sha] => {
                    let file = m.files.len().checked_sub(1).ok_or_else(|| bad("a block before any file"))?;
                    let offset: u64 = offset.parse().map_err(|_| bad("bad offset"))?;
                    let len: u32 = len.parse().map_err(|_| bad("bad length"))?;
                    if len == 0 || len > MAX_BLOCK {
                        return Err(bad("bad length"));
                    }
                    if offset < end {
                        return Err(bad("blocks overlap or are out of order"));
                    }
                    end = offset.checked_add(len as u64).filter(|e| *e <= m.files[file].size).ok_or_else(|| bad("past the end of the file"))?;
                    m.blocks.push(Block { file, offset, len, sha256: unhex(sha).ok_or_else(|| bad("bad SHA-256"))?, at });
                    at += (len as u64).next_multiple_of(ALIGN);
                }
                _ => return Err(bad("not understood")),
            }
        }
        if m.build.is_empty() || m.product.is_empty() || m.blocks.is_empty() {
            return Err("the manifest names no build, product or blocks".into());
        }
        m.pack_len = at;
        Ok(m)
    }

    /// Bytes that are downloaded for it.
    pub fn download_len(&self) -> u64 {
        self.blocks.iter().map(|b| b.len as u64).sum()
    }

    pub fn file(&self, name: &str) -> Option<usize> {
        self.files.iter().position(|f| f.name == name)
    }

    pub fn blocks_of(&self, file: usize) -> impl Iterator<Item = &Block> {
        self.blocks.iter().filter(move |b| b.file == file)
    }

    /// What goes at the very start of a pack, once every block is in it.
    pub fn head(&self) -> Vec<u8> {
        let mut h = vec![0u8; HEAD];
        h[..16].copy_from_slice(MAGIC);
        h[16..48].copy_from_slice(&self.id);
        h[48..56].copy_from_slice(&self.pack_len.to_le_bytes());
        let sum = Sha256::digest(&h[..56]);
        h[56..88].copy_from_slice(&sum);
        h
    }
}

impl Block {
    pub fn is_right(&self, data: &[u8]) -> bool {
        data.len() == self.len as usize && Sha256::digest(data)[..] == self.sha256[..]
    }
}

/// Reads at a place without moving a shared position.
pub trait At {
    fn read_at(&self, off: u64, buf: &mut [u8]) -> io::Result<()>;
}

impl At for File {
    #[cfg(unix)]
    fn read_at(&self, off: u64, buf: &mut [u8]) -> io::Result<()> {
        std::os::unix::fs::FileExt::read_exact_at(self, buf, off)
    }
    #[cfg(windows)]
    fn read_at(&self, off: u64, buf: &mut [u8]) -> io::Result<()> {
        let mut done = 0;
        while done < buf.len() {
            let n = std::os::windows::fs::FileExt::seek_read(self, &mut buf[done..], off + done as u64)?;
            if n == 0 {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            done += n;
        }
        Ok(())
    }
}

/// A finished pack for `manifest`. Every block is checked each time it is read.
pub struct Pack<R> {
    from: R,
    manifest: Manifest,
}

impl<R: At> Pack<R> {
    /// Fails when there is no finished pack here, or one that was made for another manifest.
    pub fn open(from: R, manifest: Manifest) -> io::Result<Pack<R>> {
        let mut h = vec![0u8; HEAD];
        from.read_at(0, &mut h)?;
        if h != manifest.head() {
            let why = if h[..16] == MAGIC[..] { "the copy of macOS here is for another version of the installer" } else { "there is no finished copy of macOS here" };
            return Err(io::Error::new(io::ErrorKind::NotFound, why));
        }
        Ok(Pack { from, manifest })
    }

    pub fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    /// The block's bytes, or an error when they cannot be read or are not the right ones.
    pub fn read(&self, b: &Block) -> io::Result<Vec<u8>> {
        let mut data = vec![0u8; b.len as usize];
        self.from.read_at(b.at, &mut data)?;
        if !b.is_right(&data) {
            return Err(io::Error::new(io::ErrorKind::InvalidData, format!("the block at {} of {} is damaged", b.offset, self.manifest.files[b.file].name)));
        }
        Ok(data)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    impl At for Vec<u8> {
        fn read_at(&self, off: u64, buf: &mut [u8]) -> io::Result<()> {
            let s = self.get(off as usize..off as usize + buf.len()).ok_or(io::ErrorKind::UnexpectedEof)?;
            buf.copy_from_slice(s);
            Ok(())
        }
    }

    fn sha(b: &[u8]) -> String {
        hex(&Sha256::digest(b))
    }

    fn sample() -> (Manifest, Vec<u8>) {
        let (a, b, c) = (vec![1u8; 5000], vec![2u8; 4096], vec![3u8; 10]);
        let text = format!(
            "# test\nbuild 26C62\nproduct 001-1\nfile 20000 chunklist ab one.pkg https://x/one.pkg\nblock 0 5000 {}\nblock 9000 4096 {}\nfile 10 plain 4096 two.dmg https://x/two.dmg\nblock 0 10 {}\n",
            sha(&a), sha(&b), sha(&c)
        );
        let m = Manifest::parse(&text).unwrap();
        let mut pack = vec![0u8; m.pack_len as usize];
        for (bl, d) in m.blocks.iter().zip([&a, &b, &c]) {
            pack[bl.at as usize..bl.at as usize + d.len()].copy_from_slice(d);
        }
        pack[..HEAD].copy_from_slice(&m.head());
        (m, pack)
    }

    #[test]
    fn a_pack_gives_back_its_blocks() {
        let (m, pack) = sample();
        assert_eq!(m.blocks.iter().map(|b| b.at).collect::<Vec<_>>(), [FIRST, FIRST + 8192, FIRST + 12288]);
        assert_eq!((m.pack_len, m.download_len()), (FIRST + 16384, 9106));
        let p = Pack::open(pack, m.clone()).unwrap();
        assert_eq!(p.read(&m.blocks[0]).unwrap(), vec![1u8; 5000]);
        assert_eq!(p.read(&m.blocks[2]).unwrap(), vec![3u8; 10]);
    }

    #[test]
    fn a_changed_block_is_refused_and_the_others_still_read() {
        let (m, mut pack) = sample();
        pack[m.blocks[1].at as usize + 7] ^= 1;
        let p = Pack::open(pack, m.clone()).unwrap();
        assert_eq!(p.read(&m.blocks[1]).unwrap_err().kind(), io::ErrorKind::InvalidData);
        assert!(p.read(&m.blocks[0]).is_ok());
    }

    #[test]
    fn an_unfinished_pack_or_one_for_another_manifest_does_not_open() {
        let (m, pack) = sample();
        let mut unfinished = pack.clone();
        unfinished[..HEAD].fill(0);
        assert!(Pack::open(unfinished, m.clone()).is_err());
        let mut other = m;
        other.id[0] ^= 1;
        assert!(Pack::open(pack, other).is_err());
        assert!(Pack::open(vec![0u8; 100], sample().0).is_err());
    }

    #[test]
    fn a_bad_manifest_is_refused() {
        let s = "0".repeat(64);
        let file = "build b\nproduct p\nfile 100 plain 4096 n https://x\n";
        for bad in [
            String::new(),
            format!("build b\nproduct p\nblock 0 1 {s}"),
            format!("{file}block 0 0 {s}"),
            format!("{file}block 90 20 {s}"),
            format!("{file}block 10 10 {s}\nblock 15 10 {s}"),
            format!("{file}block 0 10 12"),
            format!("{file}block 18446744073709551615 10 {s}"),
            format!("{file}nonsense"),
            format!("build b\nproduct p\nfile 100 plain 4096 n file:///etc\nblock 0 1 {s}"),
        ] {
            assert!(Manifest::parse(&bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn the_embedded_manifest_is_valid() {
        if let Some(m) = Manifest::embedded() {
            assert!(m.pack_len > m.download_len());
        }
    }
}
