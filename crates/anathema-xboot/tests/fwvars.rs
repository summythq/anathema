use anathema_xboot::fwvars::*;

// ---- a table with regions and fields, assembled by hand ----

fn pkg(content: &[u8]) -> Vec<u8> {
    let l = content.len() + 2;
    [vec![0x40 | (l & 0xf) as u8, (l >> 4) as u8], content.to_vec()].concat()
}
fn dword(v: u32) -> Vec<u8> {
    [vec![0x0c], v.to_le_bytes().to_vec()].concat()
}
/// bits of a field element: PkgLength's encoding without its own bytes
fn bits(n: u32) -> Vec<u8> {
    if n < 0x40 { vec![n as u8] } else { vec![0x40 | (n & 0xf) as u8, (n >> 4) as u8] }
}
fn region(name: &str, space: u8, base: Vec<u8>, len: Vec<u8>) -> Vec<u8> {
    [vec![0x5b, 0x80], name.as_bytes().to_vec(), vec![space], base, len].concat()
}
fn field(name: &str, elements: &[(&str, u32)]) -> Vec<u8> {
    let mut c = [name.as_bytes().to_vec(), vec![0x10]].concat();
    for (n, b) in elements {
        if n.is_empty() {
            c.push(0);
        } else {
            c.extend_from_slice(n.as_bytes());
        }
        c.extend_from_slice(&bits(*b));
    }
    [vec![0x5b, 0x81], pkg(&c)].concat()
}
fn table(body: &[Vec<u8>]) -> Vec<u8> {
    [vec![0u8; 36], body.concat(), vec![0u8; 8]].concat()
}

const BASE: u32 = 0x8da8_b000;

fn gnvs(elements: &[(&str, u32)]) -> Vec<u8> {
    table(&[region("GNVS", 0, dword(BASE), vec![0x0b, 0x00, 0x01]), field("GNVS", elements)])
}

fn run(t: &[u8], mem: &[u8], secrets: &[Vec<u8>]) -> String {
    list(
        &[t],
        &|_, _| true,
        &mut |at, buf: &mut [u8]| {
            let o = (at - BASE as u64) as usize;
            let n = buf.len().min(mem.len() - o);
            buf[..n].copy_from_slice(&mem[o..o + n]);
        },
        secrets,
        0,
    )
}

#[test]
fn numbers_are_listed_with_their_place() {
    let t = gnvs(&[("OSYS", 16), ("SMIF", 8), ("", 8), ("BIT0", 1), ("BIT1", 3), ("", 4), ("ZERO", 8), ("M64B", 64), ("M32B", 32)]);
    let mut mem = vec![0u8; 0x100];
    mem[0..3].copy_from_slice(&[0xdf, 0x07, 5]);
    mem[4] = 0b1011;
    mem[6..14].copy_from_slice(&0x40_0000_0000u64.to_le_bytes());
    mem[14..18].copy_from_slice(&0x9000_0000u32.to_le_bytes());
    let out = run(&t, &mem, &[]);
    let lines: Vec<&str> = out.lines().filter(|l| !l.starts_with('#')).collect();
    assert_eq!(
        lines,
        ["region GNVS 0x8da8b000 0x100", "OSYS 0 16 0x7df", "SMIF 16 8 0x5", "BIT0 32 1 0x1", "BIT1 33 3 0x5",
         "M64B 48 64 0x4000000000", "M32B 112 32 0x90000000"]
    );
}

#[test]
fn base_and_length_through_names() {
    let names = [b"\x08PNVB".to_vec(), dword(0x8daa_3b18), b"\x08PNVL".to_vec(), vec![0x0b, 0x2a, 0x02]].concat();
    let t = table(&[names, region("PNVA", 0, b"PNVB".to_vec(), b"PNVL".to_vec())]);
    assert_eq!(regions(&[&t]), [Region { name: *b"PNVA", base: 0x8daa_3b18, len: 0x22a }]);
}

#[test]
fn only_memory_that_may_be_read_is_read() {
    // i/o space, a computed address, a length out of all proportion
    let t = table(&[
        region("PMIO", 1, dword(0x1800), vec![0x0a, 0x80]),
        region("DYNA", 0, vec![0x68], vec![0x0a, 0x80]),
        region("HUGE", 0, dword(0x8000_0000), dword(0x1000_0000)),
        region("TPMR", 0, dword(0xfed4_0000), vec![0x0b, 0x00, 0x10]),
        field("TPMR", &[("ACC0", 8)]),
    ]);
    let r = regions(&[&t]);
    assert_eq!(r.len(), 1);
    let out = list(&[&t], &|base, _| base < 0x9000_0000, &mut |_, _| panic!("a device register was read"), &[], 1);
    assert!(out.contains("CAUTION: the address of 1 network card"));
    assert!(out.contains("# region TPMR 0xfed40000 0x1000 not read"));
}

#[test]
fn texts_keys_and_addresses_are_not_kept() {
    let mac = [0x02, 0x1a, 0x2b, 0x3c, 0x4d, 0x5e];
    let t = gnvs(&[
        ("SER1", 64), ("SER2", 64), // "S7XNS0W123456789" in two numbers
        ("PW0_", 8), ("PW1_", 8), ("PW2_", 8), ("PW3_", 8), ("PW4_", 8), ("PW5_", 8), // a password, a letter each
        ("NMAC", 48), ("M0__", 8), ("M1__", 8), ("M2__", 8), ("M3__", 8), ("M4__", 8), ("M5__", 8), // twice a MAC
        ("KSV0", 32), ("WIDE", 64), ("PIN_", 32), ("", 32), ("CRTT", 8),
    ]);
    let mut mem = vec![0u8; 0x100];
    mem[..16].copy_from_slice(b"S7XNS0W123456789");
    mem[16..22].copy_from_slice(b"hunter");
    mem[22..28].copy_from_slice(&mac);
    let back: Vec<u8> = mac.iter().rev().copied().collect();
    mem[28..34].copy_from_slice(&back);
    mem[34..38].copy_from_slice(&0x1234_5678u32.to_le_bytes());
    mem[38..46].copy_from_slice(&0x9f3c_11d2_0b77_e441u64.to_le_bytes());
    mem[46..50].copy_from_slice(b"hunt");
    mem[54] = 119;
    let out = run(&t, &mem, &[mac.to_vec()]);
    let kept: Vec<&str> = out.lines().filter(|l| !l.starts_with('#') && !l.starts_with("region")).collect();
    assert_eq!(kept, ["CRTT 432 8 0x77"], "{out}");
    // what is left out is named, never shown
    assert!(out.contains("# PIN_") && out.contains("# KSV0") && out.contains("# PW0_"));
    for secret in ["0x58", "0x68", "5e4d3c2b1a02", "021a2b3c4d5e", "0x12345678", "9f3c11d20b77e441", "746e7568"] {
        assert!(!out.contains(secret), "{secret} in\n{out}");
    }
}

#[test]
fn wide_text_too() {
    let t = gnvs(&[("W0__", 16), ("W1__", 16), ("W2__", 16), ("W3__", 16), ("W4__", 16)]);
    let mut mem = vec![0u8; 0x100];
    for (i, c) in b"ABC12".iter().enumerate() {
        mem[2 * i] = *c;
    }
    assert!(run(&t, &mem, &[]).lines().all(|l| l.starts_with('#') || l.starts_with("region")));
}

#[test]
fn identifiers_from_smbios() {
    let s = |t: u8, body: &[u8], strings: &[u8]| [vec![t, 4 + body.len() as u8, t, 0], body.to_vec(), strings.to_vec()].concat();
    let uuid: Vec<u8> = (1..=16).collect();
    let system = s(1, &[&[1, 2, 0, 3][..], &uuid, &[6, 4, 0]].concat(), b"Maker\0Model\0SN-1234\0SKU-99\0\0");
    let board = s(2, &[1, 0, 0, 2, 3], b"Maker\0BSN-77\0None\0\0");
    let end = s(127, &[], b"\0\0");
    let ids = smbios_identifiers(&[system, board, end].concat());
    assert_eq!(ids, [b"SN-1234".to_vec(), b"SKU-99".to_vec(), uuid, b"BSN-77".to_vec(), b"None".to_vec()]);
    assert!(smbios_identifiers(&[]).is_empty());
    assert!(smbios_identifiers(&[1, 0, 0, 0]).is_empty());
    // cut off anywhere: no panic
    let whole = s(1, &[&[1, 2, 0, 3][..], &[0; 16], &[6, 4, 0]].concat(), b"a\0b\0cdefg\0h\0\0");
    for n in 0..whole.len() {
        smbios_identifiers(&whole[..n]);
    }
}

#[test]
fn broken_tables_never_panic() {
    let t = gnvs(&[("OSYS", 16), ("", 100), ("AAAA", 200)]);
    for n in 0..t.len() {
        run(&t[..n], &[0xff; 0x100], &[]);
    }
    for i in 36..t.len() {
        let mut c = t.clone();
        c[i] ^= 0xff;
        list(&[&c], &|_, _| true, &mut |_, b: &mut [u8]| b.fill(0xff), &[], 0);
    }
}

#[test]
fn a_region_with_a_buffer_is_not_read_at_all() {
    let t = gnvs(&[("WFUN", 32), ("BUDA", 1024), ("ERCO", 32)]);
    let out = list(&[&t], &|_, _| true, &mut |_, _| panic!("read"), &[], 0);
    assert!(out.contains("# region GNVS 0x8da8b000 0x100 not read: BUDA is a buffer"));
}

#[test]
fn network_address_from_the_serial_number_capability() {
    let mut c = vec![0u8; 4096];
    c[0x100..0x104].copy_from_slice(&0x1501_0001u32.to_le_bytes());
    c[0x150..0x154].copy_from_slice(&0x0001_0003u32.to_le_bytes());
    c[0x154..0x15c].copy_from_slice(&[0x5e, 0x4d, 0x3c, 0xff, 0xff, 0x2b, 0x1a, 0x02]);
    assert_eq!(network_address(&c), Some(vec![0x02, 0x1a, 0x2b, 0x3c, 0x4d, 0x5e]));
    c[0x154..0x15c].fill(0);
    assert_eq!(network_address(&c), None);
    assert_eq!(network_address(&[0xff; 4096]), None);
    assert_eq!(network_address(&[0; 256]), None);
}
