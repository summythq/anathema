use anathema_xboot::fwcfg::{
    find_file, probe_file, qemu_signs, scanout_wanted, with_scanout_arg, with_switch_arg, FileEntry, Ports, Probe,
    KEY_FILE_DIR, KEY_SIGNATURE, GUESTBLOB_ARG, GUESTBLOB_FILE, SCANOUT_FILE, SCANOUT_MAX,
};
use std::collections::HashMap;

/// fw_cfg as seen through the two ports: a selector write rewinds to the item's start, reads past the end give 0,
/// an unknown key reads as 0xff (nothing there)
struct Fake {
    items: HashMap<u16, Vec<u8>>,
    cur: Option<u16>,
    off: usize,
    selects: Vec<u16>,
}

impl Fake {
    fn new(items: HashMap<u16, Vec<u8>>) -> Self {
        Fake { items, cur: None, off: 0, selects: Vec::new() }
    }

    /// signature plus a directory of (name, select, content) files
    fn qemu(files: &[(&str, u16, &[u8])]) -> Self {
        let mut items = HashMap::new();
        items.insert(KEY_SIGNATURE, b"QEMU".to_vec());
        let mut dir = (files.len() as u32).to_be_bytes().to_vec();
        for (name, sel, data) in files {
            dir.extend_from_slice(&(data.len() as u32).to_be_bytes());
            dir.extend_from_slice(&sel.to_be_bytes());
            dir.extend_from_slice(&[0, 0]);
            let mut n = [0u8; 56];
            n[..name.len()].copy_from_slice(name.as_bytes());
            dir.extend_from_slice(&n);
            items.insert(*sel, data.to_vec());
        }
        items.insert(KEY_FILE_DIR, dir);
        Fake::new(items)
    }
}

impl Ports for Fake {
    fn select(&mut self, key: u16) {
        self.cur = Some(key);
        self.off = 0;
        self.selects.push(key);
    }
    fn read_byte(&mut self) -> u8 {
        let b = match self.cur.and_then(|k| self.items.get(&k)) {
            Some(d) => d.get(self.off).copied().unwrap_or(0),
            None => 0xff,
        };
        self.off += 1;
        b
    }
}

fn other_files() -> Vec<(&'static str, u16, &'static [u8])> {
    vec![("bootorder", 0x20, b"/pci@i0cf8/x\0"), ("etc/acpi/tables", 0x21, &[1, 2, 3]), ("etc/e820", 0x22, &[0; 20])]
}

#[test]
fn scanout_content_variants() {
    for yes in [&b"1"[..], b"1\0", b"1\n", b"1\r\n", b"1\n\0"] {
        assert!(scanout_wanted(yes), "{:?}", yes);
    }
    for no in [&b""[..], b"0", b"0\0", b"11", b" 1", b"1 ", b"yes", b"\x001", b"true", b"1\n1"] {
        assert!(!scanout_wanted(no), "{:?}", no);
    }
}

#[test]
fn directory_walk_finds_the_file_among_others() {
    let mut files = other_files();
    files.push((SCANOUT_FILE, 0x23, b"1"));
    files.push(("opt/anthem/scanout2", 0x24, b"0"));
    let mut f = Fake::qemu(&files);
    assert_eq!(find_file(&mut f, SCANOUT_FILE), Some(FileEntry { size: 1, select: 0x23 }));
    assert_eq!(find_file(&mut f, "opt/anthem/scanout2"), Some(FileEntry { size: 1, select: 0x24 }));
    // a prefix of a listed name is not that name
    assert_eq!(find_file(&mut f, "opt/anthem/scan"), None);
    assert_eq!(find_file(&mut f, "etc/e820"), Some(FileEntry { size: 20, select: 0x22 }));
}

#[test]
fn a_56_byte_name_without_nul_matches() {
    let long = "opt/anthem/".to_string() + &"x".repeat(45);
    assert_eq!(long.len(), 56);
    let mut f = Fake::qemu(&[(long.as_str(), 0x30, b"1")]);
    assert_eq!(find_file(&mut f, &long), Some(FileEntry { size: 1, select: 0x30 }));
}

#[test]
fn probe_reads_the_file() {
    let mut files = other_files();
    files.push((SCANOUT_FILE, 0x23, b"1\0"));
    let mut f = Fake::qemu(&files);
    assert_eq!(probe_file(&mut f, SCANOUT_FILE, SCANOUT_MAX), Probe::Content(b"1\0".to_vec()));
    assert_eq!(f.selects, vec![KEY_SIGNATURE, KEY_FILE_DIR, 0x23]);
}

#[test]
fn probe_without_device_stops_at_the_signature() {
    // nothing behind the ports: every read is 0xff
    let mut f = Fake::new(HashMap::new());
    assert_eq!(probe_file(&mut f, SCANOUT_FILE, SCANOUT_MAX), Probe::NoDevice);
    assert_eq!(f.selects, vec![KEY_SIGNATURE]);
}

#[test]
fn probe_without_the_file() {
    let mut f = Fake::qemu(&other_files());
    assert_eq!(probe_file(&mut f, SCANOUT_FILE, SCANOUT_MAX), Probe::NoFile);
    let mut empty = Fake::qemu(&[]);
    assert_eq!(probe_file(&mut empty, SCANOUT_FILE, SCANOUT_MAX), Probe::NoFile);
}

#[test]
fn probe_of_an_oversized_file_reads_nothing() {
    let big = vec![b'1'; 100];
    let mut f = Fake::qemu(&[(SCANOUT_FILE, 0x23, &big)]);
    assert_eq!(probe_file(&mut f, SCANOUT_FILE, SCANOUT_MAX), Probe::TooBig(100));
    assert!(!f.selects.contains(&0x23));
}

#[test]
fn absurd_directory_count_is_not_walked() {
    let mut items = HashMap::new();
    items.insert(KEY_SIGNATURE, b"QEMU".to_vec());
    items.insert(KEY_FILE_DIR, vec![0xff, 0xff, 0xff, 0xff]);
    let mut f = Fake::new(items);
    assert_eq!(probe_file(&mut f, SCANOUT_FILE, SCANOUT_MAX), Probe::NoFile);
}

#[test]
fn qemu_needs_the_hypervisor_bit_and_a_qemu_sign() {
    let kvm = *b"KVMKVMKVM\0\0\0";
    let tcg = *b"TCGTCGTCGTCG";
    let hyperv = *b"Microsoft Hv";
    let vmware = *b"VMwareVMware";
    let none = [0u8; 12];
    assert!(qemu_signs(true, &[kvm, none], None));
    assert!(qemu_signs(true, &[hyperv, kvm], None));
    assert!(qemu_signs(true, &[tcg, none], None));
    assert!(qemu_signs(true, &[none, none], Some(b"BOCHS ")));
    assert!(!qemu_signs(true, &[vmware, none], Some(b"VMWARE")));
    assert!(!qemu_signs(true, &[hyperv, none], Some(b"VRTUAL")));
    assert!(!qemu_signs(true, &[none, none], None));
    // a real PC: never, whatever the other leaves say
    assert!(!qemu_signs(false, &[kvm, tcg], Some(b"BOCHS ")));
    assert!(!qemu_signs(false, &[none, none], Some(b"ALASKA")));
}

#[test]
fn scanout_arg_is_appended_once() {
    let on = Probe::Content(b"1".to_vec());
    let (a, line) = with_scanout_arg("-v serial=3", &on);
    assert_eq!(a, "-v serial=3 anfb_scanout=1");
    assert_eq!(line, "fw_cfg: opt/anthem/scanout=1 -> anfb_scanout=1");
    let (a, _) = with_scanout_arg("", &on);
    assert_eq!(a, "anfb_scanout=1");
}

#[test]
fn xargs_choice_wins() {
    let on = Probe::Content(b"1\n".to_vec());
    for own in ["-v anfb_scanout=0", "anfb_scanout=1 -v", "-v anfb_scanout="] {
        let (a, line) = with_scanout_arg(own, &on);
        assert_eq!(a, own);
        assert!(line.contains("already has anfb_scanout="), "{}", line);
    }
    // another arg that only ends in the same name is not the user's choice
    let (a, _) = with_scanout_arg("-v xanfb_scanout=0", &on);
    assert_eq!(a, "-v xanfb_scanout=0 anfb_scanout=1");
}

#[test]
fn everything_else_adds_nothing() {
    let args = "-v serial=3";
    for (p, want) in [
        (Probe::NotQemu, "fw_cfg: not probed (no QEMU signs in cpuid or acpi)"),
        (Probe::NoDevice, "fw_cfg: not present"),
        (Probe::NoFile, "fw_cfg: no opt/anthem/scanout, nothing added"),
        (Probe::TooBig(100), "fw_cfg: opt/anthem/scanout is 100 bytes, not a switch, nothing added"),
        (Probe::Content(b"0\0".to_vec()), "fw_cfg: opt/anthem/scanout=\"0\\x00\" -> nothing added"),
    ] {
        let (a, line) = with_scanout_arg(args, &p);
        assert_eq!(a, args);
        assert_eq!(line, want);
    }
}

// opt/anthem/guestblob: found next to opt/anthem/scanout, and turned into anfb_guestblob=1 the same way
#[test]
fn guestblob_switch() {
    let mut files = other_files();
    files.push((SCANOUT_FILE, 0x23, b"1"));
    files.push((GUESTBLOB_FILE, 0x24, b"1\0"));
    let mut f = Fake::qemu(&files);
    assert_eq!(probe_file(&mut f, GUESTBLOB_FILE, SCANOUT_MAX), Probe::Content(b"1\0".to_vec()));
    let (args, note) = with_switch_arg("-v anfb=1", &Probe::Content(b"1".to_vec()), GUESTBLOB_FILE, GUESTBLOB_ARG);
    assert_eq!(args, "-v anfb=1 anfb_guestblob=1");
    assert!(note.contains("opt/anthem/guestblob=1 -> anfb_guestblob=1"), "{}", note);
    let (args, note) = with_switch_arg("anfb_guestblob=0", &Probe::Content(b"1".to_vec()), GUESTBLOB_FILE, GUESTBLOB_ARG);
    assert_eq!(args, "anfb_guestblob=0", "the command line wins");
    assert!(note.contains("kept"), "{}", note);
    let (args, _) = with_switch_arg("-v", &Probe::NoFile, GUESTBLOB_FILE, GUESTBLOB_ARG);
    assert_eq!(args, "-v");
    let (args, _) = with_switch_arg("-v", &Probe::Content(b"0".to_vec()), GUESTBLOB_FILE, GUESTBLOB_ARG);
    assert_eq!(args, "-v");
    // scanout's own wrapper is unchanged
    let (args, _) = with_scanout_arg("-v", &Probe::Content(b"1".to_vec()));
    assert_eq!(args, "-v anfb_scanout=1");
}
