use anathema_xboot::dt::build_device_tree_with_identity;
use anathema_xboot::identity::{Field, Identity, State};

// plainly not a Mac's values
const UUID: &str = "00112233-4455-6677-8899-AABBCCDDEEFF";

fn sample() -> Identity {
    Identity::new("Test1,2", "TESTSERIAL01", "TESTBOARDSERIAL01", UUID, "0A0B0C0D0E0F").unwrap()
}

fn has(hay: &[u8], needle: &[u8]) -> bool {
    hay.windows(needle.len()).any(|w| w == needle)
}

fn tree(state: &State) -> Vec<u8> {
    build_device_tree_with_identity(&[7; 64], &[9; 16], &[], None, 100_000_000, None, &[], &[], state)
}

#[test]
fn a_whole_file_reads_back() {
    let file = sample().render();
    assert_eq!(Identity::parse(file.as_bytes()), Some(sample()));
    assert!(file.len() < 300);
}

#[test]
fn a_file_with_any_byte_changed_or_cut_is_damaged_and_changes_nothing() {
    let file = sample().render().into_bytes();
    let own = tree(&State::Off);
    for i in 0..file.len() {
        let mut bad = file.clone();
        bad[i] ^= 1;
        assert!(matches!(State::from_file(Some(&bad)), State::Damaged), "byte {i} changed");
        assert!(matches!(State::from_file(Some(&file[..i])), State::Damaged), "cut at {i}");
    }
    assert!(matches!(State::from_file(Some(&[file.clone(), b"\n".to_vec()].concat())), State::Damaged));
    assert!(matches!(State::from_file(Some(&[b'a'; 5000])), State::Damaged));
    let damaged = tree(&State::Damaged);
    assert!(has(&damaged, b"Anathema1,1\0") && has(&damaged, &[9; 16]) && has(&damaged, b"damaged\0"));
    assert!(!has(&damaged, b"serial-number") && !has(&damaged, b"anathema-mlb"));
    assert!(!has(&own, b"anathema-identity") && has(&own, b"Anathema1,1\0") && has(&own, &[9; 16]));
}

#[test]
fn macos_gets_all_five_values_and_not_the_pcs() {
    let state = State::from_file(Some(sample().render().as_bytes()));
    let t = tree(&state);
    for v in [&b"Test1,2\0"[..], b"TESTSERIAL01\0", b"TESTBOARDSERIAL01", &[10, 11, 12, 13, 14, 15], b"on\0"] {
        assert!(has(&t, v), "{v:?}");
    }
    let uuid: Vec<u8> = (0..16).map(|i| i * 0x11).collect();
    assert_eq!(t.windows(16).filter(|w| *w == uuid).count(), 2, "system-id and platform-uuid");
    assert!(!has(&t, b"Anathema1,1") && !has(&t, &[9; 16]));
}

#[test]
fn nothing_meant_for_a_log_holds_a_value() {
    let state = State::On(sample());
    let text = format!("{} {:?} {:?}", state.note(), state, sample());
    for v in ["Test1,2", "TESTSERIAL01", "TESTBOARDSERIAL01", "0011", "0A0B", "10, 11"] {
        assert!(!text.contains(v), "{v}");
    }
}

#[test]
fn each_value_is_checked_for_its_form() {
    let new = |m, s, b, u, r| Identity::new(m, s, b, u, r).err();
    let (m, s, b, r) = ("Test1,2", "TESTSERIAL01", "TESTBOARDSERIAL01", "0A0B0C0D0E0F");
    for bad in ["", "Test", "Test1", "1,1", "Test1,", "Test 1,1", "Test1,1a", "T\n1,1"] {
        assert_eq!(new(bad, s, b, UUID, r), Some(Field::Model), "{bad:?}");
    }
    for bad in ["", "SHORT", "lowercase123", "HAS SPACE 12", "FARTOOLONGFORASERIAL"] {
        assert_eq!(new(m, bad, b, UUID, r), Some(Field::Serial), "{bad:?}");
    }
    assert_eq!(new(m, s, "SHORT", UUID, r), Some(Field::BoardSerial));
    for bad in ["", "00000000-0000-0000-0000-000000000000", "00112233445566778899AABBCCDDEEFF", "0011223-34455-6677-8899-AABBCCDDEEFF", "é0112233-4455-6677-8899-AABBCCDDEEF"] {
        assert_eq!(new(m, s, b, bad, r), Some(Field::Uuid), "{bad:?}");
    }
    for bad in ["", "000000000000", "0A0B0C0D0E", "0A0B0C0D0E0G", "+A0B0C0D0E0F"] {
        assert_eq!(new(m, s, b, UUID, bad), Some(Field::Rom), "{bad:?}");
    }
}
