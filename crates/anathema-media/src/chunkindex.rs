//! Pinned chunk indexes: where each chunk of a chunked Apple stream is, how long it is, its SHA-256 and whether
//! the build needs it. Facts about Apple's files (offsets, lengths, hashes), no Apple bytes. With one, a range plan
//! fetches only the needed chunks in a few requests instead of walking thousands of chunk headers one round trip
//! at a time, and every chunk read is checked against it. They are made once per pinned build by
//! `anathema-media m27-index` (the Rosetta cryptex patch in InstallAssistant.pkg) and `kdk-index` (the KDK's
//! pbzx payload) and live in `crates/anathema-media/index/`.
//!
//! Format: `key value` lines, then `chunks N`, then one tab separated line per chunk:
//! `head stored len need sha256 [resync] [ranges]`. `head` is the offset of the chunk's 16 byte header (in the
//! patch for a cryptex, in the KDK's Payload for the KDK); `resync` (KDK) is where the first cpio header in the
//! chunk's decoded bytes starts (`-` when none does); `ranges` (KDK) are the dmg byte ranges reading the chunk
//! touches, `a-b,c-d` (end exclusive).

use crate::ridiff::KnownChunk;
use anyhow::{bail, ensure, Context, Result};
use std::sync::OnceLock;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Chunk {
    pub head: u64,
    pub stored: u64,
    pub len: u64,
    pub need: bool,
    pub sha256: [u8; 32],
    pub resync: Option<u64>,
    pub ranges: Vec<(u64, u64)>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Index {
    /// `ridiff` (a cryptex patch) or `kdk`
    pub kind: String,
    pub build: String,
    /// the zip member (ridiff) or the dmg's file name (kdk)
    pub member: String,
    /// bytes of the member (ridiff) or of the dmg (kdk): an index never applies to a file of another size
    pub size: u64,
    /// paths whose contents are not needed (what `need` was worked out for)
    pub skip: Vec<String>,
    /// KDK: dmg ranges read to get to the Payload (UDIF tables, HFS+ catalog, xar TOC)
    pub meta: Vec<(u64, u64)>,
    /// KDK: offset and length of `KDK.pkg/Payload` in KernelDebugKit.pkg
    pub payload: Option<(u64, u64)>,
    pub chunks: Vec<Chunk>,
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn unhex32(s: &str) -> Result<[u8; 32]> {
    ensure!(s.len() == 64, "bad sha256 {s:?}");
    let mut out = [0u8; 32];
    for (i, o) in out.iter_mut().enumerate() {
        *o = u8::from_str_radix(&s[2 * i..2 * i + 2], 16)?;
    }
    Ok(out)
}

fn ranges_text(v: &[(u64, u64)]) -> String {
    v.iter().map(|(a, b)| format!("{a}-{b}")).collect::<Vec<_>>().join(",")
}

fn parse_ranges(s: &str) -> Result<Vec<(u64, u64)>> {
    s.split(',')
        .filter(|x| !x.is_empty())
        .map(|x| {
            let (a, b) = x.split_once('-').context("bad range")?;
            Ok((a.parse()?, b.parse()?))
        })
        .collect()
}

impl Index {
    pub fn format(&self) -> String {
        let mut t = String::from("anathema chunk index 1\n");
        t += &format!("kind {}\nbuild {}\nmember {}\nsize {}\n", self.kind, self.build, self.member, self.size);
        for s in &self.skip {
            t += &format!("skip {s}\n");
        }
        if !self.meta.is_empty() {
            t += &format!("meta {}\n", ranges_text(&self.meta));
        }
        if let Some((o, n)) = self.payload {
            t += &format!("payload {o} {n}\n");
        }
        t += &format!("chunks {}\n", self.chunks.len());
        for c in &self.chunks {
            t += &format!("{}\t{}\t{}\t{}\t{}", c.head, c.stored, c.len, c.need as u8, hex(&c.sha256));
            if self.kind == "kdk" {
                t += &format!("\t{}\t{}", c.resync.map_or("-".to_string(), |r| r.to_string()), ranges_text(&c.ranges));
            }
            t += "\n";
        }
        t
    }

    pub fn parse(text: &str) -> Result<Index> {
        let mut lines = text.lines();
        ensure!(lines.next() == Some("anathema chunk index 1"), "not a chunk index");
        let mut ix = Index::default();
        let mut count = None;
        for l in lines.by_ref() {
            let (k, v) = l.split_once(' ').unwrap_or((l, ""));
            match k {
                "kind" => ix.kind = v.into(),
                "build" => ix.build = v.into(),
                "member" => ix.member = v.into(),
                "size" => ix.size = v.parse()?,
                "skip" => ix.skip.push(v.into()),
                "meta" => ix.meta = parse_ranges(v)?,
                "payload" => {
                    let (o, n) = v.split_once(' ').context("bad payload line")?;
                    ix.payload = Some((o.parse()?, n.parse()?));
                }
                "chunks" => {
                    count = Some(v.parse::<usize>()?);
                    break;
                }
                _ => bail!("unknown chunk index line {l:?}"),
            }
        }
        let count = count.context("chunk index without chunks")?;
        for l in lines {
            let c: Vec<&str> = l.split('\t').collect();
            ensure!(c.len() >= 5, "short chunk line {l:?}");
            ix.chunks.push(Chunk {
                head: c[0].parse()?,
                stored: c[1].parse()?,
                len: c[2].parse()?,
                need: c[3] == "1",
                sha256: unhex32(c[4])?,
                resync: c.get(5).filter(|r| **r != "-").map(|r| r.parse()).transpose()?,
                ranges: c.get(6).map(|r| parse_ranges(r)).transpose()?.unwrap_or_default(),
            });
        }
        ensure!(ix.chunks.len() == count, "chunk index says {count} chunks, has {}", ix.chunks.len());
        Ok(ix)
    }

    /// The chunk table as ridiff takes it.
    pub fn known(&self) -> Vec<KnownChunk> {
        self.chunks.iter().map(|c| KnownChunk { head: c.head, stored: c.stored, len: c.len, sha256: c.sha256, need: c.need }).collect()
    }

    /// Byte ranges (of the patch or the Payload) of the needed chunks, headers included, neighbours joined.
    pub fn needed(&self) -> Vec<(u64, u64)> {
        let mut out: Vec<(u64, u64)> = Vec::new();
        for c in self.chunks.iter().filter(|c| c.need) {
            let (a, b) = (c.head, c.head + 16 + c.stored);
            match out.last_mut() {
                Some((_, e)) if *e == a => *e = b,
                _ => out.push((a, b)),
            }
        }
        out
    }
}

const PINNED: [&str; 2] = [include_str!("../index/26C62-cryptex-system-rosetta.txt"), include_str!("../index/26C60-kdk.txt")];

/// The pinned indexes (parsed once; a damaged one is left out and says so).
pub fn pinned() -> &'static [Index] {
    static P: OnceLock<Vec<Index>> = OnceLock::new();
    P.get_or_init(|| {
        PINNED
            .iter()
            .filter_map(|t| match Index::parse(t) {
                Ok(i) => Some(i),
                Err(e) => {
                    eprintln!("note: a pinned chunk index does not parse ({e:#})");
                    None
                }
            })
            .collect()
    })
}

/// The pinned index of this kind for this member (a patch's zip path, or a KDK build) and size, if there is one.
/// `ANATHEMA_NO_CHUNK_INDEX=1` ignores them (the walk and whole-file paths, for comparing against them).
pub fn find(kind: &str, member: &str, size: u64) -> Option<&'static Index> {
    if std::env::var_os("ANATHEMA_NO_CHUNK_INDEX").is_some_and(|v| v == "1") {
        return None;
    }
    pinned().iter().find(|i| i.kind == kind && i.member == member && i.size == size)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_and_needed_ranges() {
        let ix = Index {
            kind: "kdk".into(),
            build: "X".into(),
            member: "m".into(),
            size: 99,
            skip: vec!["a/b".into()],
            meta: vec![(0, 10), (90, 99)],
            payload: Some((5, 80)),
            chunks: vec![
                Chunk { head: 12, stored: 10, len: 20, need: true, sha256: [1; 32], resync: Some(3), ranges: vec![(20, 40)] },
                Chunk { head: 38, stored: 4, len: 20, need: true, sha256: [2; 32], resync: None, ranges: vec![] },
                Chunk { head: 58, stored: 4, len: 20, need: false, sha256: [3; 32], resync: None, ranges: vec![(50, 60)] },
                Chunk { head: 78, stored: 2, len: 5, need: true, sha256: [4; 32], resync: Some(0), ranges: vec![(60, 61), (62, 70)] },
            ],
        };
        let t = ix.format();
        assert_eq!(Index::parse(&t).unwrap(), ix);
        assert_eq!(ix.needed(), [(12, 58), (78, 96)]);
        assert!(Index::parse(&t.replace("chunks 4", "chunks 5")).is_err());
        assert!(Index::parse("something else").is_err());
    }

    #[test]
    fn the_pinned_indexes_parse() {
        assert_eq!(pinned().len(), PINNED.len());
        for i in pinned() {
            assert!(!i.chunks.is_empty() && i.chunks.iter().any(|c| c.need) && i.chunks.iter().any(|c| !c.need), "{} {}", i.kind, i.build);
            // consecutive: every chunk starts where the one before ends
            for w in i.chunks.windows(2) {
                assert_eq!(w[0].head + 16 + w[0].stored, w[1].head);
            }
        }
    }
}
