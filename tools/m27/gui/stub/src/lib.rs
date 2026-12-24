//! The check of what the firmware read off the stick, apart from the firmware so it can be tested on the host.
//!
//! image/mkefi.py puts a `.sums` section beside the kernel and the initial file system: `ANXSUMS1`, the block size,
//! four zero bytes, then for each of the two its length and one SHA-256 a block. A block that does not match is read
//! from the stick once more, and so is the table, since the bad block can be in either.
#![cfg_attr(not(test), no_std)]

extern crate alloc;

use alloc::vec;
use sha2::{Digest, Sha256};

pub const MAGIC: &[u8; 8] = b"ANXSUMS1";
/// mkefi.py writes the same.
pub const BLOCK: usize = 1 << 20;
/// The two checked parts, in the order of the table.
pub const LINUX: usize = 0;
pub const INITRD: usize = 1;

/// Which of the file's sections a second read is of.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Which {
    Sums,
    Part(usize),
}

/// The digests of each part, if the table is whole and says these lengths.
fn digests(sums: &[u8], lens: [usize; 2]) -> Option<[&[u8]; 2]> {
    if sums.get(..8)? != MAGIC || sums.get(8..12)? != (BLOCK as u32).to_le_bytes() {
        return None;
    }
    let mut at = 16;
    let mut out: [&[u8]; 2] = [&[], &[]];
    for (i, &len) in lens.iter().enumerate() {
        if sums.get(at..at + 8)? != (len as u64).to_le_bytes() {
            return None;
        }
        let n = len.div_ceil(BLOCK) * 32;
        out[i] = sums.get(at + 8..at + 8 + n)?;
        at += 8 + n;
    }
    Some(out)
}

fn matches(block: &[u8], digest: &[u8]) -> bool {
    Sha256::digest(block).as_slice() == digest
}

/// Checks both parts block by block, putting right in memory what a second read gets right. `again` reads bytes of a
/// section from the stick anew (offset within the section) and says whether it could. `progress` is told the bytes
/// done and in all after each block. Ok: how many blocks needed the second read. Err: the stick cannot be read.
pub fn check(parts: [&mut [u8]; 2], sums: &mut [u8], again: &mut dyn FnMut(Which, usize, &mut [u8]) -> bool, progress: &mut dyn FnMut(usize, usize)) -> Result<usize, ()> {
    let lens = [parts[0].len(), parts[1].len()];
    let total = lens[0] + lens[1];
    let mut fresh = vec![0u8; sums.len()];
    if digests(sums, lens).is_none() {
        if !again(Which::Sums, 0, &mut fresh) || digests(&fresh, lens).is_none() {
            return Err(());
        }
        sums.copy_from_slice(&fresh);
    }
    let (mut done, mut repaired) = (0, 0);
    let mut buf = vec![0u8; BLOCK];
    for (p, part) in parts.into_iter().enumerate() {
        for (i, block) in part.chunks_mut(BLOCK).enumerate() {
            let at = i * 32..i * 32 + 32;
            if !digests(sums, lens).is_some_and(|d| matches(block, &d[p][at.clone()])) {
                repaired += 1;
                if again(Which::Sums, 0, &mut fresh) && digests(&fresh, lens).is_some() {
                    sums.copy_from_slice(&fresh);
                }
                let want = &digests(sums, lens).ok_or(())?[p][at];
                let buf = &mut buf[..block.len()];
                if again(Which::Part(p), i * BLOCK, buf) && matches(buf, want) {
                    block.copy_from_slice(buf);
                } else if !matches(block, want) {
                    // (the other way round: the table was the bad read, and the block had been right all along)
                    return Err(());
                }
            }
            done += block.len();
            progress(done, total);
        }
    }
    Ok(repaired)
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec::Vec;

    fn table(parts: [&[u8]; 2]) -> Vec<u8> {
        let mut t = MAGIC.to_vec();
        t.extend((BLOCK as u32).to_le_bytes());
        t.extend([0; 4]);
        for p in parts {
            t.extend((p.len() as u64).to_le_bytes());
            p.chunks(BLOCK).for_each(|b| t.extend(Sha256::digest(b)));
        }
        t
    }

    fn data() -> (Vec<u8>, Vec<u8>, Vec<u8>) {
        let linux: Vec<u8> = (0..BLOCK + 5).map(|i| (i * 7) as u8).collect();
        let initrd: Vec<u8> = (0..3 * BLOCK).map(|i| (i * 11 + i / 4096) as u8).collect();
        let sums = table([&linux, &initrd]);
        (linux, initrd, sums)
    }

    /// Runs the check on damaged copies; second reads come from `stick`, the file as the second read finds it.
    fn run(mem: &mut [Vec<u8>; 3], stick: &[Vec<u8>; 3]) -> (Result<usize, ()>, Vec<(Which, usize)>) {
        let mut reads = Vec::new();
        let [l, i, s] = mem;
        let r = check([l, i], s, &mut |w, off, buf| {
            reads.push((w, off));
            let from = match w { Which::Part(p) => &stick[p], Which::Sums => &stick[2] };
            buf.copy_from_slice(&from[off..off + buf.len()]);
            true
        }, &mut |_, _| {});
        (r, reads)
    }

    fn good() -> [Vec<u8>; 3] {
        let (l, i, s) = data();
        [l, i, s]
    }

    #[test]
    fn a_whole_file_is_not_read_twice() {
        let (r, reads) = run(&mut good(), &good());
        assert_eq!(r, Ok(0));
        assert!(reads.is_empty());
    }

    #[test]
    fn one_bad_block_is_read_again_and_put_right() {
        for (part, at) in [(LINUX, 3), (LINUX, BLOCK + 4), (INITRD, 2 * BLOCK + 9)] {
            let mut mem = good();
            mem[part][at] ^= 1;
            let (r, reads) = run(&mut mem, &good());
            assert_eq!(r, Ok(1));
            assert_eq!(reads, [(Which::Sums, 0), (Which::Part(part), at / BLOCK * BLOCK)]);
            assert!(mem == good());
        }
    }

    #[test]
    fn a_block_bad_both_times_fails() {
        let mut mem = good();
        mem[INITRD][BLOCK] ^= 1;
        let mut stick = good();
        stick[INITRD][BLOCK] ^= 1;
        assert_eq!(run(&mut mem, &stick).0, Err(()));
    }

    #[test]
    fn a_bad_table_is_read_again() {
        for at in [0, 9, 16, 30, 70] {
            let mut mem = good();
            mem[2][at] ^= 1;
            assert!(run(&mut mem, &good()).0.is_ok(), "byte {at}");
            assert!(mem == good(), "byte {at}");
        }
    }

    #[test]
    fn a_stick_that_cannot_be_read_again_fails() {
        let mut mem = good();
        mem[LINUX][0] ^= 1;
        let [l, i, s] = &mut mem;
        assert_eq!(check([l, i], s, &mut |_, _, _| false, &mut |_, _| {}), Err(()));
    }

    #[test]
    fn progress_ends_at_the_whole_length() {
        let [mut l, mut i, mut s] = good();
        let mut last = (0, 0);
        check([&mut l, &mut i], &mut s, &mut |_, _, _| false, &mut |d, t| last = (d, t)).unwrap();
        assert_eq!(last, (l.len() + i.len(), l.len() + i.len()));
    }
}
