use anathema_media::trustcache::{encode, Entry, FLAG_M27AOT, HASH_SHA256};
use anathema_xboot::boot_data::{amfi_pairing, AMFI_TAKE_OVER_TEXT};
use anathema_xboot::trustlist::{can_replace, check, sha256, stop_message, Fault, List, NO_LIST_ARG, SLOT_READER_TEXT};
use anathema_xboot::update::{undo_damaged, Esp, Outcome, UNDO};
use std::collections::BTreeMap;

fn list(n: u8) -> Vec<u8> {
    let e: Vec<Entry> = (0..n).map(|i| Entry { cdhash: [i + 1; 20], hash_type: HASH_SHA256, flags: FLAG_M27AOT }).collect();
    encode(&[7; 16], &e).unwrap()
}

/// A kext collection whose AnathemaAMFI has a slot of `room` bytes that starts with `list`, laid out as build.sh does.
fn kc(room: usize, list: &[u8]) -> Vec<u8> {
    let mut b = [&b"collection AnathemaTCSlot "[..], AMFI_TAKE_OVER_TEXT, b"\0", SLOT_READER_TEXT].concat();
    b.extend((room as u32 + 24).to_le_bytes());
    b.extend([0; 12]);
    b.extend(b"AnathemaTCSlot1\0");
    b.extend((room as u32).to_le_bytes());
    b.extend((list.len() as u32).to_le_bytes());
    b.extend(list);
    b.resize(b.len() + room - list.len(), 0);
    b.extend([0x55; 400]);
    b
}

fn mark(kc: &[u8]) -> usize {
    kc.windows(16).position(|w| w == b"AnathemaTCSlot1\0").unwrap()
}

#[test]
fn sha256_matches_known_answers() {
    let hex = |b: &[u8]| sha256(b).iter().map(|b| format!("{b:02x}")).collect::<String>();
    assert_eq!(hex(b""), "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855");
    assert_eq!(hex(b"abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    assert_eq!(hex(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"), "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1");
    assert_eq!(hex(&vec![b'a'; 1_000_000]), "cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0");
}

#[test]
fn a_whole_list_is_good() {
    for n in [1, 2, 200] {
        let l = list(n);
        for room in [l.len(), l.len() + 1000] {
            assert_eq!(check(&kc(room, &l), false), Ok(List::Good(n as usize)));
            assert!(can_replace(&kc(room, &l)));
        }
    }
}

/// The case of the test boots (one flipped bit), for every byte AnathemaAMFI needs: the slot's size, its mark, room and
/// length, the list's header, entries and checksum. The argument for a build without a list lets none of it through.
#[test]
fn any_damaged_byte_stops_the_start() {
    let l = list(4);
    let whole = kc(300, &l);
    let at = mark(&whole);
    let size = at - 16..at - 12;
    for i in size.chain(at..at + 24 + l.len()) {
        for to in [whole[i] ^ 1, whole[i] ^ 0x80, !whole[i], 0, 0xff] {
            if to == whole[i] {
                continue;
            }
            let mut b = whole.clone();
            b[i] = to;
            for without_list in [false, true] {
                let got = check(&b, without_list);
                assert!(matches!(got, Err(Fault::Missing | Fault::Damaged(_))), "byte {} from the mark set to {to:#x}: {got:?}", i as i64 - at as i64);
            }
            assert!(!can_replace(&b));
            // the takeover alone does not notice: this collection was started before
            assert!(amfi_pairing(&b, true).is_ok());
        }
    }
    let with = |i: usize, v: &[u8]| {
        let mut b = whole.clone();
        b[i..i + v.len()].copy_from_slice(v);
        check(&b, false)
    };
    assert_eq!(with(at, b"a"), Err(Fault::Missing));
    assert_eq!(with(at + 20, &[0; 4]), Err(Fault::Damaged("its length is gone")));
    assert_eq!(with(at + 24 + l.len() - 1, &[whole[at + 24 + l.len() - 1] ^ 1]), Err(Fault::Damaged("checksum does not match")));
}

#[test]
fn cut_short_doubled_or_unsorted_is_damage() {
    let l = list(4);
    let whole = kc(300, &l);
    for end in mark(&whole)..mark(&whole) + 24 + 300 {
        assert!(check(&whole[..end], true).is_err(), "cut at {end}");
    }
    let two = [whole.clone(), whole.clone()].concat();
    assert!(matches!(check(&two, true), Err(Fault::Damaged(_))));
    // a right checksum over entries out of order
    let mut l = l;
    l[32] = 9;
    let n = l.len() - 32;
    let sum = sha256(&l[..n]);
    l[n..].copy_from_slice(&sum);
    assert_eq!(check(&kc(300, &l), true), Err(Fault::Damaged("entries not sorted or duplicated")));
}

/// A build without a list (M27_TRUST_CACHE=0) starts only when its boot arguments say so.
#[test]
fn an_empty_list_starts_only_on_purpose() {
    for empty in [kc(300, &[]), kc(300, &list(0))] {
        assert_eq!(check(&empty, false), Err(Fault::Empty));
        assert_eq!(check(&empty, true), Ok(List::LeftOut));
        assert!(!can_replace(&empty));
    }
}

/// An AnathemaAMFI from before the list has neither the slot nor its text, and starts as it did.
#[test]
fn an_older_collection_still_starts() {
    for old in [AMFI_TAKE_OVER_TEXT, b""] {
        assert_eq!(check(old, false), Ok(List::NotRead));
        assert!(!can_replace(old));
    }
}

/// The loader tells by this text whether AnathemaAMFI reads a list, and by the word before the slot how large the slot
/// is: both come from AnathemaAMFI's sources.
#[test]
fn the_kext_has_what_the_loader_looks_for() {
    let text = std::str::from_utf8(SLOT_READER_TEXT).unwrap().trim_end_matches('\0');
    let c = include_str!("../../../tools/m27/kext/AnathemaAMFI/trustcache.c");
    assert!(c.contains(&format!("case ANX_TC_SLOT: return \"{text}\";")));
    let h = include_str!("../../../tools/m27/kext/AnathemaAMFI/trustcache.h");
    assert!(h.contains("struct anx_tc_room {\n    uint32_t size, zero[3];\n    uint8_t slot[];\n};"));
    let build = include_str!("../../../tools/m27/kext/AnathemaAMFI/build.sh");
    assert!(build.contains("struct { unsigned int size, zero[3]; unsigned char slot[$((24 + ROOM))]; } anx_tc_room"));
}

#[derive(Default)]
struct Files(BTreeMap<String, Vec<u8>>);
impl Esp for Files {
    fn read(&mut self, p: &str) -> Option<Vec<u8>> {
        self.0.get(p).cloned()
    }
    fn exists(&mut self, p: &str) -> Option<bool> {
        Some(self.0.contains_key(p))
    }
    fn write(&mut self, p: &str, data: &[u8]) -> bool {
        self.0.insert(p.into(), data.to_vec());
        true
    }
    fn remove(&mut self, p: &str) -> bool {
        self.0.remove(p).is_some()
    }
    fn rename(&mut self, from: &str, to: &str) -> bool {
        self.0.remove(from).map(|d| self.0.insert(to.into(), d)).is_some()
    }
}

/// The collection to go back to is held to the same rule: one with a damaged mark or length would hang just the same.
#[test]
fn only_a_whole_earlier_collection_is_gone_back_to() {
    let good = kc(300, &list(4));
    let at = mark(&good);
    let (mut no_mark, mut no_length) = (good.clone(), good.clone());
    no_mark[at] ^= 1;
    no_length[at + 20..at + 24].fill(0);
    for (prev, want) in [
        (good.clone(), Outcome::RolledBack),
        (no_mark.clone(), Outcome::Nothing),
        (no_length, Outcome::Nothing),
        (kc(300, &[]), Outcome::Nothing),
    ] {
        let mut f = Files::default();
        f.write("anathema/xkc.bin", &no_mark);
        f.write("anathema/xkc.bin.prev", &prev);
        f.write(UNDO, b"version=0.2.0\nprevious=0.2.0\ntries=0\ntarget=anathema/xkc.bin\nend\n");
        assert_eq!(undo_damaged(&mut f, can_replace, &mut String::new()), want);
        assert_eq!(f.0["anathema/xkc.bin"], if want == Outcome::RolledBack { &good } else { &no_mark }[..]);
    }
}

#[test]
fn the_message_says_what_is_wrong_and_how_to_go_on() {
    let m = stop_message(Fault::Damaged("checksum does not match"));
    for part in ["\\anathema\\xkc.bin", "is damaged (checksum does not match)", "restart the computer. After 3 starts", "To start macOS again", "anathema.summyt.net/help", "install stick", "with your files on it"] {
        assert!(m.contains(part), "{part}: {m}");
    }
    assert!(!m.contains(NO_LIST_ARG));
    assert!(stop_message(Fault::Empty).contains("is empty") && stop_message(Fault::Empty).contains(NO_LIST_ARG));
}
