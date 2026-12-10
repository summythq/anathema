//! LZRAVEN decoder tests. The vectors in tests/data/lzraven were produced by Apple's own
//! libcompression encoder (COMPRESSION_LZRAVEN) from our own data.

use anathema_media::lzraven;
use sha2::{Digest, Sha256};
use std::fs;
use std::io::Read;
use std::path::PathBuf;
use std::time::Instant;

fn hex(d: &[u8]) -> String {
    d.iter().map(|b| format!("{b:02x}")).collect()
}

fn sha(d: &[u8]) -> String {
    hex(&Sha256::digest(d))
}

/// (name, compressed bytes, expected sha256, expected length)
fn vectors() -> Vec<(String, Vec<u8>, String, usize)> {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/data/lzraven");
    let mut out = Vec::new();
    let mut names: Vec<_> = fs::read_dir(&dir)
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "lzr"))
        .collect();
    names.sort();
    for p in names {
        let meta = fs::read_to_string(p.with_extension("sha256")).unwrap();
        let mut it = meta.split_whitespace();
        let hash = it.next().unwrap().to_string();
        let len: usize = it.next().unwrap().parse().unwrap();
        out.push((p.file_stem().unwrap().to_string_lossy().into_owned(), fs::read(&p).unwrap(), hash, len));
    }
    out
}

#[test]
fn apple_vectors_decode() {
    let v = vectors();
    assert_eq!(v.len(), 9, "expected 9 vectors");
    for (name, comp, hash, len) in v {
        let out = lzraven::decode(&comp, len).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(out.len(), len, "{name} length");
        assert_eq!(sha(&out), hash, "{name} sha256");
        // A wrong expected length must be an error, not a short or long success.
        assert!(lzraven::decode(&comp, len + 1).is_err(), "{name}: len+1 accepted");
        if len > 0 {
            assert!(lzraven::decode(&comp, len - 1).is_err(), "{name}: len-1 accepted");
        }
    }
}

#[test]
fn malformed_never_panics() {
    let mut seed = 0x1234_5678_9abc_def0u64;
    let mut next = move || {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (seed >> 33) as usize
    };
    for (name, comp, _, len) in vectors() {
        // truncations
        for i in 0..50 {
            let cut = comp.len() * i / 50;
            let _ = lzraven::decode(&comp[..cut], len);
        }
        // single-byte corruptions
        for _ in 0..200 {
            let mut c = comp.clone();
            let at = next() % c.len();
            c[at] ^= (next() % 255) as u8 + 1;
            let _ = lzraven::decode(&c, len);
            // a hostile expected_len must not blow up either
            let _ = lzraven::decode(&c, next() % (len + 1024));
        }
        eprintln!("{name}: ok");
    }
}

#[test]
fn throughput() {
    let (_, comp, _, len) = vectors().into_iter().find(|v| v.0 == "binary8m").unwrap();
    let reps = 5;
    let t = Instant::now();
    for _ in 0..reps {
        let out = lzraven::decode(&comp, len).unwrap();
        assert_eq!(out.len(), len);
    }
    let s = t.elapsed().as_secs_f64();
    eprintln!("lzraven throughput: {:.1} MB/s ({} bytes x{} in {:.3}s)", (len * reps) as f64 / s / 1e6, len, reps, s);
}

#[test]
#[ignore]
fn real_pbzm_payload() {
    let Ok(path) = std::env::var("M27_PAYLOAD000") else {
        eprintln!("M27_PAYLOAD000 not set, skipping");
        return;
    };
    let mut h = Sha256::new();
    let mut f = fs::File::open(&path).unwrap();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = f.read(&mut buf).unwrap();
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    assert_eq!(hex(&h.finalize()), "300d084d716ebc9cd05b4612ee3d7a15a22d6d3a352070600c0e9cc3e6d154f5");

    let mut rd = anathema_media::kdk::pbzx::Pbzx::new(fs::File::open(&path).unwrap(), 4).unwrap();
    let mut out = Vec::new();
    let t = Instant::now();
    rd.read_to_end(&mut out).unwrap();
    eprintln!("pbzm decoded {} bytes in {:.3}s", out.len(), t.elapsed().as_secs_f64());
    assert_eq!(sha(&out), "cad1c01a3073050aada4675bbaae238397b4d929f3ae1b38643b645a6c0dfabb");
}
