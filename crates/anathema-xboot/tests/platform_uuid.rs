use anathema_xboot::platform_uuid::{choose, smbios_system_uuid, Source};

// type 0 (BIOS, one string), type 1 (system) with the given UUID, type 127 (end)
fn table(uuid: [u8; 16]) -> Vec<u8> {
    let mut t = vec![0, 0x18, 0, 0];
    t.extend_from_slice(&[0; 0x14]);
    t.extend_from_slice(b"EDK II\0\0");
    t.extend_from_slice(&[1, 0x1b, 1, 0, 1, 2, 3, 4]);
    t.extend_from_slice(&uuid);
    t.extend_from_slice(&[6, 0, 0]);
    t.extend_from_slice(b"QEMU\0Standard PC\0\0");
    t.extend_from_slice(&[127, 4, 2, 0, 0, 0]);
    t
}

// dmidecode prints 4c4c4544-0038-4810-8035-b4c04f4a4d32 for these stored bytes (first three fields little-endian)
const STORED: [u8; 16] = [0x44, 0x45, 0x4c, 0x4c, 0x38, 0x00, 0x10, 0x48, 0x80, 0x35, 0xb4, 0xc0, 0x4f, 0x4a, 0x4d, 0x32];
const TEXT_ORDER: [u8; 16] = [0x4c, 0x4c, 0x45, 0x44, 0x00, 0x38, 0x48, 0x10, 0x80, 0x35, 0xb4, 0xc0, 0x4f, 0x4a, 0x4d, 0x32];

#[test]
fn board_uuid_in_text_order() {
    assert_eq!(smbios_system_uuid(&table(STORED)), Some(TEXT_ORDER));
}

#[test]
fn unset_board_uuid_is_none() {
    assert_eq!(smbios_system_uuid(&table([0; 16])), None);
    assert_eq!(smbios_system_uuid(&table([0xff; 16])), None);
    assert_eq!(smbios_system_uuid(&[]), None);
    assert_eq!(smbios_system_uuid(&table(STORED)[..30]), None, "cut table");
}

// the bug: a new uuid at every boot. Two boots of one machine must give the same uuid, whatever the fresh bytes are
#[test]
fn same_uuid_every_boot() {
    let board = smbios_system_uuid(&table(STORED));
    assert_eq!(choose(board, None, [1; 16]), choose(board, None, [2; 16]));
    assert_eq!(choose(board, None, [1; 16]).1, Source::Smbios);

    // no board uuid (QEMU without -uuid): the first boot makes one, the next boots read it back from NVRAM
    let (first, src) = choose(None, None, [7; 16]);
    assert_eq!(src, Source::New);
    assert_eq!(choose(None, Some(&first), [9; 16]), (first, Source::Saved));
}

#[test]
fn new_uuid_is_version_4_and_bad_saved_values_are_ignored() {
    let (u, _) = choose(None, None, [0xff; 16]);
    assert_eq!(u[6] >> 4, 4);
    assert_eq!(u[8] >> 6, 2);
    assert_eq!(choose(None, Some(&[0; 16]), [3; 16]).1, Source::New, "zeros");
    assert_eq!(choose(None, Some(&[5; 8]), [3; 16]).1, Source::New, "short");
    let board = Some(TEXT_ORDER);
    assert_eq!(choose(board, Some(&[5; 16]), [3; 16]), (TEXT_ORDER, Source::Smbios), "the board wins over nvram");
}
