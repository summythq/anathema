//! The install's trust cache (the list of its system programs, made by anathema-core from the finished volume) lives
//! inside AnathemaAMFI in `anathema/xkc.bin`, in a slot the kext was built with (tools/m27/kext/AnathemaAMFI/build.sh;
//! anathema-media trustcache::embed writes it). An update's xkc.bin is built once for everybody, so its slot is empty:
//! written as it comes, it would drop the list and AnathemaAMFI would mark no program as part of the system. The
//! list is carried over; what an update that replaces programs changes in it is in programs.rs.

use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

const SLOT_MARK: &[u8; 16] = b"AnathemaTCSlot1\0";
const MAGIC: &[u8; 4] = b"ANTC";
const HEADER_LEN: usize = 32;
const ENTRY_LEN: usize = 22;
const TRAILER_LEN: usize = 32;

/// Where the slot is: the offset of its room (after the mark, room and length words), its room, its list's length.
fn slot(image: &[u8]) -> Result<Option<(usize, usize, usize)>, String> {
    let mut at = image.windows(SLOT_MARK.len()).enumerate().filter(|(_, w)| w == SLOT_MARK).map(|(i, _)| i);
    let Some(start) = at.next() else { return Ok(None) };
    if at.next().is_some() {
        return Err("more than one place for the trust cache".into());
    }
    let head = start + SLOT_MARK.len();
    let word = |o: usize| image.get(o..o + 4).map(|b| u32::from_le_bytes(b.try_into().unwrap()) as usize);
    let (Some(room), Some(len)) = (word(head), word(head + 4)) else { return Err("the trust cache slot is cut short".into()) };
    if len > room || image.len() < head + 8 + room {
        return Err("the trust cache slot is cut short".into());
    }
    Ok(Some((head + 8, room, len)))
}

/// A list as AnathemaAMFI reads it: header, sorted entries, SHA-256 of the rest.
fn valid(list: &[u8]) -> bool {
    let word = |o: usize| u32::from_le_bytes(list[o..o + 4].try_into().unwrap()) as usize;
    list.len() >= HEADER_LEN + TRAILER_LEN
        && &list[..4] == MAGIC
        && word(4) == 1
        && list.len() == HEADER_LEN + word(24) * ENTRY_LEN + TRAILER_LEN
        && Sha256::digest(&list[..list.len() - TRAILER_LEN])[..] == list[list.len() - TRAILER_LEN..]
}

/// On an entry: the last update that changed programs added this one, or replaced its program. AnathemaAMFI and the
/// loader do not look at it. The next update takes the side out that is not on the disk any more (programs.rs).
pub const LAST_UPDATE: u8 = 0x10;
/// what the entry is (tools/m27/kext/AnathemaAMFI/trustcache.h)
pub const KINDS: u8 = 0x0f;

/// A list, read: cdhash to hash type and flags.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct List {
    uuid: [u8; 16],
    pub entries: BTreeMap<[u8; 20], (u8, u8)>,
}

impl List {
    pub fn has(&self, h: &[u8; 20]) -> bool {
        self.entries.contains_key(h)
    }

    fn encode(&self) -> Vec<u8> {
        let mut b = MAGIC.to_vec();
        b.extend_from_slice(&1u32.to_le_bytes());
        b.extend_from_slice(&self.uuid);
        b.extend_from_slice(&(self.entries.len() as u32).to_le_bytes());
        b.extend_from_slice(&[0; 4]);
        for (h, (kind, flags)) in &self.entries {
            b.extend_from_slice(h);
            b.extend_from_slice(&[*kind, *flags]);
        }
        let sum = Sha256::digest(&b);
        b.extend_from_slice(&sum);
        b
    }
}

/// The list in the collection `image`. None: it has no whole one.
pub fn read(image: &[u8]) -> Option<List> {
    let (at, _, len) = slot(image).ok()??;
    let b = &image[at..at + len];
    if !valid(b) {
        return None;
    }
    let mut entries = BTreeMap::new();
    let mut last: Option<[u8; 20]> = None;
    for e in b[HEADER_LEN..len - TRAILER_LEN].chunks(ENTRY_LEN) {
        let h: [u8; 20] = e[..20].try_into().unwrap();
        if last.is_some_and(|l| l >= h) {
            return None;
        }
        last = Some(h);
        entries.insert(h, (e[20], e[21]));
    }
    Some(List { uuid: b[8..24].try_into().unwrap(), entries })
}

/// Puts `list` into the collection `image`, in place of the one it has.
pub fn put(image: &mut [u8], list: &List) -> Result<(), String> {
    let Some((at, room, _)) = slot(image)? else { return Err("no place for the list of system programs".into()) };
    let b = list.encode();
    if b.len() > room {
        return Err(format!("room for {room} bytes of the list of system programs, {} needed", b.len()));
    }
    image[at..at + room].fill(0);
    image[at..at + b.len()].copy_from_slice(&b);
    image[at - 4..at].copy_from_slice(&(b.len() as u32).to_le_bytes());
    Ok(())
}

#[derive(Debug, PartialEq, Eq)]
pub enum Carried {
    /// there is no list to carry, and the new collection reads none
    Nothing,
    /// the list, this many bytes, is now in the new collection
    List(usize),
}

/// Puts the list from the installed `old` xkc.bin into the update's `new` one. Fails, so nothing is installed, when
/// there is a list and the new collection has no room for it: installing would quietly turn the platform mark off. And
/// when the new collection needs a list and there is no whole one to give it: the loader would not start it.
pub fn carry(old: &[u8], new: &mut [u8]) -> Result<Carried, String> {
    let list = match slot(old) {
        Ok(Some((at, _, len))) if len > 0 && valid(&old[at..at + len]) => old[at..at + len].to_vec(),
        _ if slot(new)?.is_some() => {
            return Err("the update's kext collection needs the list of system programs, and this Mac's has no whole one".into());
        }
        _ => return Ok(Carried::Nothing),
    };
    let Some((at, room, _)) = slot(new)? else {
        return Err("the update's kext collection has no place for this Mac's list of system programs".into());
    };
    if list.len() > room {
        return Err(format!("the update's kext collection has room for {room} bytes of the list of system programs, this Mac's has {}", list.len()));
    }
    let r = &mut new[at..at + room];
    r.fill(0);
    r[..list.len()].copy_from_slice(&list);
    new[at - 4..at].copy_from_slice(&(list.len() as u32).to_le_bytes());
    Ok(Carried::List(list.len()))
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(crate) fn list(n: usize) -> Vec<u8> {
        let mut b = vec![0u8; HEADER_LEN];
        b[..4].copy_from_slice(MAGIC);
        b[4..8].copy_from_slice(&1u32.to_le_bytes());
        b[24..28].copy_from_slice(&(n as u32).to_le_bytes());
        for i in 0..n {
            let mut e = [i as u8 + 1; ENTRY_LEN];
            e[20] = 2;
            e[21] = 1;
            b.extend_from_slice(&e);
        }
        let h = Sha256::digest(&b);
        b.extend_from_slice(&h);
        b
    }

    pub(crate) fn image(room: usize, list: &[u8]) -> Vec<u8> {
        let mut i = b"collection".to_vec();
        i.extend_from_slice(SLOT_MARK);
        i.extend_from_slice(&(room as u32).to_le_bytes());
        i.extend_from_slice(&(list.len() as u32).to_le_bytes());
        let mut r = vec![0u8; room];
        r[..list.len()].copy_from_slice(list);
        i.extend(r);
        i.extend_from_slice(b"after");
        i
    }

    #[test]
    fn the_installed_list_goes_into_the_update() {
        let l = list(3);
        let (old, mut new) = (image(200, &l), image(300, &[]));
        assert_eq!(carry(&old, &mut new), Ok(Carried::List(l.len())));
        assert_eq!(new, image(300, &l));
        // a list already in the update's collection is replaced by this Mac's
        let mut new = image(300, &list(5));
        assert_eq!(carry(&old, &mut new), Ok(Carried::List(l.len())));
        assert_eq!(new, image(300, &l));
    }

    #[test]
    fn no_room_for_the_list_refuses() {
        let old = image(200, &list(3));
        assert!(carry(&old, &mut b"no slot here".to_vec()).is_err());
        assert!(carry(&old, &mut image(list(3).len() - 1, &[])).is_err());
        let mut two = image(300, &[]);
        two.extend(image(300, &[]));
        assert!(carry(&old, &mut two).is_err());
    }

    #[test]
    fn without_a_whole_list_only_a_collection_that_reads_none_goes_in() {
        for old in [b"old collection".to_vec(), image(200, &[]), {
            let mut bad = image(200, &list(3));
            bad[10 + 16 + 8 + 40] ^= 1; // inside the list
            bad
        }] {
            assert!(carry(&old, &mut image(300, &[])).is_err());
            let mut new = b"no slot here".to_vec();
            assert_eq!(carry(&old, &mut new), Ok(Carried::Nothing));
            assert_eq!(new, b"no slot here");
        }
    }
}
