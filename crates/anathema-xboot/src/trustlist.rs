//! The install's list of system programs, checked before the kernel starts. It lives in the kext collection, in
//! AnathemaAMFI's slot (tools/m27/kext/AnathemaAMFI/trustcache.h has the format). When it is damaged AnathemaAMFI
//! rejects all of it, as it must, and then no program counts as part of the system: securityd answers Apple's own
//! programs as strangers, the login window takes the password and hangs. A list that is missing or empty ends the same
//! way. So an AnathemaAMFI that reads a list is only started with a whole one: anything else stops the start here, or
//! brings the earlier collection back (update.rs, `undo_damaged`). AnathemaAMFI still checks the list itself.

use alloc::format;
use alloc::string::String;
use core::fmt;

const SLOT_MARK: &[u8; 16] = b"AnathemaTCSlot1\0";
/// mark, room u32, length u32
const SLOT_HEADER: usize = 24;
/// AnathemaAMFI keeps the size of its slot this far before the mark (`struct anx_tc_room`, trustcache.h)
const SIZE_BEFORE: usize = 16;
const HEADER: usize = 32;
const ENTRY: usize = 22;
const TRAILER: usize = 32;
const CDHASH: usize = 20;
const MAX_ENTRIES: usize = 1 << 20;

/// One of the reasons AnathemaAMFI can log (trustcache.c, anx_tc_reason). Only one that reads its list from a slot has
/// it, so a collection with this text and no slot has lost the slot's mark; one without the text never had a slot.
pub const SLOT_READER_TEXT: &[u8] = b"its size does not fit the room for it\0";

/// Boot argument for a build made without a list on purpose (M27_TRUST_CACHE=0): an empty list does not stop the start.
/// It does not cover a damaged list or a missing slot.
pub const NO_LIST_ARG: &str = "anx_no_trust_list=1";

/// Why a kext collection is not started.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum Fault {
    /// AnathemaAMFI reads a list, and the place for it is not there
    Missing,
    /// the place is there with nothing in it
    Empty,
    Damaged(&'static str),
}

impl fmt::Display for Fault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Fault::Missing => f.write_str("cannot be found (damaged)"),
            Fault::Empty => f.write_str("is empty"),
            Fault::Damaged(why) => write!(f, "is damaged ({why})"),
        }
    }
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum List {
    /// whole, with this many programs
    Good(usize),
    /// empty, and the caller allowed that
    LeftOut,
    /// this collection's AnathemaAMFI reads no list (`boot_data::amfi_pairing` decides about those)
    NotRead,
}

/// Whether the kext collection `kc` may be started. `without_list`: an empty list is on purpose ([`NO_LIST_ARG`]).
pub fn check(kc: &[u8], without_list: bool) -> Result<List, Fault> {
    match slot(kc) {
        Ok(None) if has(kc, SLOT_READER_TEXT) => Err(Fault::Missing),
        Ok(None) => Ok(List::NotRead),
        Ok(Some(0)) if without_list => Ok(List::LeftOut),
        Ok(Some(0)) => Err(Fault::Empty),
        Ok(Some(n)) => Ok(List::Good(n)),
        Err(why) => Err(Fault::Damaged(why)),
    }
}

/// Whether `kc` can take the place of a collection that cannot be started: only one with a whole list.
pub fn can_replace(kc: &[u8]) -> bool {
    matches!(check(kc, false), Ok(List::Good(_)))
}

/// What the loader says when it stops because of the list and there is nothing to go back to.
pub fn stop_message(fault: Fault) -> String {
    let on_purpose = match fault {
        Fault::Empty => format!("\nA build made without the list on purpose starts with {NO_LIST_ARG} in \\anathema\\xargs.txt."),
        _ => String::new(),
    };
    format!(
        "macOS is not started: the list of system programs in the kext collection (\\anathema\\xkc.bin) {fault}. macOS would \
         stop at the login window.\n\
         There is no whole earlier copy on this disk's EFI partition to go back to.\n\
         After a system update: restart the computer. After {} starts that do not reach macOS the update is undone.\n\
         Otherwise the disk may be failing, or something changed the file. To start macOS again, put a good copy of this \
         installation's own \\anathema\\xkc.bin back on the EFI partition (from a backup).\n\
         Get help first: anathema.summyt.net/help\n\
         Only if nothing else helps, start from the install stick and install again. That erases the drive you choose, with \
         your files on it.{on_purpose}",
        crate::update::MAX_TRIES
    )
}

fn word(b: &[u8], at: usize) -> Option<usize> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?) as usize)
}

fn has(kc: &[u8], text: &[u8]) -> bool {
    kc.windows(text.len()).any(|w| w == text)
}

/// How many programs the list in `kc` names, by the same rules as AnathemaAMFI's anx_tc_load_slot. `None`: no slot.
fn slot(kc: &[u8]) -> Result<Option<usize>, &'static str> {
    let mut found = kc.windows(SLOT_MARK.len()).enumerate().filter(|(_, w)| w == SLOT_MARK).map(|(i, _)| i);
    let Some(at) = found.next() else { return Ok(None) };
    if found.next().is_some() {
        return Err("there are two of them");
    }
    let slot = &kc[at..];
    let (Some(room), Some(len)) = (word(slot, 16), word(slot, 20)) else { return Err("cut short") };
    if len > room || slot.len() - SLOT_HEADER < room || at.checked_sub(SIZE_BEFORE).and_then(|b| word(kc, b)) != Some(SLOT_HEADER + room) {
        return Err("its size does not fit the room for it");
    }
    let room = &slot[SLOT_HEADER..SLOT_HEADER + room];
    if len == 0 {
        // nothing ever writes a list without its length
        return if room.iter().all(|b| *b == 0) { Ok(Some(0)) } else { Err("its length is gone") };
    }
    list(&room[..len]).map(Some)
}

fn list(b: &[u8]) -> Result<usize, &'static str> {
    if b.len() < HEADER + TRAILER {
        return Err("too short");
    }
    if !b.starts_with(b"ANTC") {
        return Err("bad magic");
    }
    if word(b, 4) != Some(1) {
        return Err("unknown version");
    }
    if word(b, 28) != Some(0) {
        return Err("reserved field not 0");
    }
    let n = word(b, 24).unwrap_or(usize::MAX);
    if n > MAX_ENTRIES {
        return Err("too many entries");
    }
    if b.len() != HEADER + n * ENTRY + TRAILER {
        return Err("size does not match the entry count");
    }
    let (body, sum) = b.split_at(b.len() - TRAILER);
    if sha256(body) != sum {
        return Err("checksum does not match");
    }
    let hash = |i: usize| &body[HEADER + i * ENTRY..][..CDHASH];
    if (1..n).any(|i| hash(i - 1) >= hash(i)) {
        return Err("entries not sorted or duplicated");
    }
    Ok(n)
}

const K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5, 0xd807aa98, 0x12835b01,
    0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc,
    0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147,
    0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116, 0x1e376c08,
    0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3, 0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208,
    0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

/// SHA-256 (FIPS 180-4). Written out here: the sha2 crate's fast paths need SSE, which the UEFI target builds without,
/// and its slow path is a feature that a workspace build would turn on for every other crate too.
pub fn sha256(data: &[u8]) -> [u8; 32] {
    let mut h: [u32; 8] = [0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19];
    let blocks = data.chunks_exact(64);
    let rest = blocks.remainder();
    let mut tail = [0u8; 128];
    tail[..rest.len()].copy_from_slice(rest);
    tail[rest.len()] = 0x80;
    let end = if rest.len() < 56 { 64 } else { 128 };
    tail[end - 8..end].copy_from_slice(&(data.len() as u64 * 8).to_be_bytes());
    for b in blocks.chain(tail[..end].chunks_exact(64)) {
        let mut w = [0u32; 64];
        for (w, b) in w.iter_mut().zip(b.chunks_exact(4)) {
            *w = u32::from_be_bytes([b[0], b[1], b[2], b[3]]);
        }
        for i in 16..64 {
            let (x, y) = (w[i - 15], w[i - 2]);
            let s0 = x.rotate_right(7) ^ x.rotate_right(18) ^ (x >> 3);
            let s1 = y.rotate_right(17) ^ y.rotate_right(19) ^ (y >> 10);
            w[i] = w[i - 16].wrapping_add(s0).wrapping_add(w[i - 7]).wrapping_add(s1);
        }
        let mut v = h;
        for i in 0..64 {
            let s1 = v[4].rotate_right(6) ^ v[4].rotate_right(11) ^ v[4].rotate_right(25);
            let ch = (v[4] & v[5]) ^ (!v[4] & v[6]);
            let t1 = v[7].wrapping_add(s1).wrapping_add(ch).wrapping_add(K[i]).wrapping_add(w[i]);
            let s0 = v[0].rotate_right(2) ^ v[0].rotate_right(13) ^ v[0].rotate_right(22);
            let t2 = s0.wrapping_add((v[0] & v[1]) ^ (v[0] & v[2]) ^ (v[1] & v[2]));
            v.rotate_right(1);
            v[4] = v[4].wrapping_add(t1);
            v[0] = t1.wrapping_add(t2);
        }
        for (h, v) in h.iter_mut().zip(v) {
            *h = h.wrapping_add(v);
        }
    }
    let mut out = [0u8; 32];
    for (o, h) in out.chunks_exact_mut(4).zip(h) {
        o.copy_from_slice(&h.to_be_bytes());
    }
    out
}
