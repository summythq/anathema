use anathema_xboot::pci64::{fits, holes, size_bar, survey, with_places_above_4g, Bdf, Need, Pci, Range};
use anathema_xboot::rebar::Config;
use std::collections::HashMap;

const MIB: u64 = 1 << 20;
const GIB: u64 = 1 << 30;
const ARGS: &str = "-v keepsyms=1 debug=0x14e npci=0x3000 dart=0 serial=3";

/// A PC: per function its config dwords and the sizes of its 64-bit BARs
#[derive(Default)]
struct Pc {
    f: HashMap<Bdf, HashMap<u16, u32>>,
    sizes: HashMap<(Bdf, u16), u64>,
    asked: Vec<(Bdf, u16)>,
}

impl Pci for Pc {
    fn read32(&mut self, at: Bdf, off: u16) -> u32 {
        self.f.get(&at).map_or(u32::MAX, |c| c.get(&off).copied().unwrap_or(0))
    }
    fn size(&mut self, at: Bdf, off: u16) -> u64 {
        self.asked.push((at, off));
        self.sizes[&(at, off)]
    }
}

impl Pc {
    fn set(&mut self, at: Bdf, off: u16, v: u32) {
        self.f.entry(at).or_default().insert(off, v);
    }
    fn device(&mut self, at: Bdf, id: u32, class: u32) {
        self.set(at, 0, id);
        self.set(at, 4, 0x0010_0007);
        self.set(at, 8, class << 8);
        self.set(at, 0x0c, 0x0080_0000);
    }
    fn bar64(&mut self, at: Bdf, n: u16, addr: u64, size: u64) {
        self.set(at, 0x10 + 4 * n, addr as u32 | 0xc);
        self.set(at, 0x14 + 4 * n, (addr >> 32) as u32);
        self.sizes.insert((at, 0x10 + 4 * n), size);
    }
    fn bridge(&mut self, at: Bdf, buses: (u8, u8), mem: Range, pref: Option<Range>) {
        if at.2 > 0 {
            // AMD's root ports are functions 1 and up, function 0 is a dummy host bridge
            self.device((at.0, at.1, 0), 0x1482_1022, 0x060000);
        }
        self.set(at, 0, 0x1483_1022);
        self.set(at, 8, 0x0604_0000);
        self.set(at, 0x0c, 0x0081_0000);
        self.set(at, 0x18, (buses.1 as u32) << 16 | (buses.0 as u32) << 8 | at.0 as u32);
        self.set(at, 0x20, (mem.1 as u32) & 0xfff0_0000 | (mem.0 >> 16) as u32 & 0xfff0);
        let p = pref.unwrap_or((0xfff0_0000, 0xf_ffff));
        self.set(at, 0x24, (p.1 as u32) & 0xfff0_0000 | (p.0 >> 16) as u32 & 0xfff0 | 0x1_0001);
        self.set(at, 0x28, (p.0 >> 32) as u32);
        self.set(at, 0x2c, (p.1 >> 32) as u32);
    }
    /// A resizable BAR capability at 0x200: BAR, sizes register, size now
    fn rebar(&mut self, at: Bdf, entries: &[(u32, u32, u64)]) {
        self.set(at, 0x100, 0x200 << 20 | 0x1000b);
        self.set(at, 0x200, 0x10015);
        for (i, &(bar, sizes, now)) in entries.iter().enumerate() {
            self.set(at, 0x204 + 8 * i as u16, sizes);
            self.set(at, 0x208 + 8 * i as u16, bar | (entries.len() as u32) << 5 | (now.trailing_zeros() - 20) << 8);
        }
    }
    fn see(&mut self) -> anathema_xboot::pci64::Survey {
        survey(self, 0, 0x7f)
    }
}

/// The A520 board from the report: 8 GB, RAM up to just under 0xe0000000, ECAM for 128 buses at 0xf0000000, a Radeon 550
/// (BAR0 resizable up to 4 GiB, BAR2 2 MiB) that the firmware put above 4 GiB
fn a520(bar0: u64) -> Pc {
    let mut pc = Pc::default();
    let card = (6, 0, 0);
    pc.bridge((0, 3, 1), (6, 6), (0xfce0_0000, 0xfcef_ffff), Some((0x8_0000_0000, 0x8_0000_0000 + bar0 + 2 * MIB - 1)));
    pc.bridge((0, 1, 2), (1, 5), (0xfcb0_0000, 0xfcdf_ffff), None);
    pc.device(card, 0x699f_1002, 0x030000);
    pc.bar64(card, 0, 0x8_0000_0000, bar0);
    pc.bar64(card, 2, 0x8_0000_0000 + bar0, 2 * MIB);
    pc.set(card, 0x24, 0xfce0_0000);
    pc.rebar(card, &[(0, 0x0001_f000, bar0)]);
    pc.device((6, 0, 1), 0xaae0_1002, 0x040300);
    pc
}
const RAM_END: u64 = 0xdbf0_0000;
const RESERVED: [Range; 2] = [(0xdbf0_0000, 0xdfff_ffff), (0xfd00_0000, 0xffff_ffff)];
const ECAM: Range = (0xf000_0000, 0xf7ff_ffff);

#[test]
fn a_radeon_550_does_not_fit_into_256_mib() {
    for bar0 in [256 * MIB, 4 * GIB] {
        let mut pc = a520(bar0);
        let s = pc.see();
        // 4 GiB counts as 256 MiB: rebar::shrink comes later
        assert_eq!(s.needs, [Need { card: (6, 0, 0), size: 258 * MIB, align: 256 * MIB }]);
        assert_eq!(s.too_large, []);
        assert_eq!(pc.asked, [((6, 0, 0), 0x18)], "only a BAR whose size no register tells is asked for it");
        let (line, note) = with_places_above_4g(ARGS, &s, RAM_END, &RESERVED, ECAM);
        assert_eq!(line, "-v keepsyms=1 debug=0x14e npci=0x1000 dart=0 serial=3");
        assert!(note.contains("06:00.0 is above 4 GiB and needs 258 MiB"), "{note}");
        assert!(note.contains("0xe0000000-0xefffffff: does not fit"), "{note}");
    }
}

#[test]
fn pcs_with_room_keep_their_boot_line() {
    let s = a520(256 * MIB).see();
    // the same board with its RAM ending at 0xd0000000, as public lspci dumps of B550 boards have it; and with the ECAM
    // window at 0xf8000000, which leaves 384 MiB in one piece
    for (ram_end, reserved, ecam) in [
        (0xcbf0_0000, [(0xcbf0_0000, 0xcfff_ffff), (0xfd00_0000, 0xffff_ffff)], ECAM),
        (RAM_END, RESERVED, (0xf800_0000, 0xfbff_ffff)),
    ] {
        let (line, note) = with_places_above_4g(ARGS, &s, ram_end, &reserved, ecam);
        assert_eq!(line, ARGS);
        assert!(note.ends_with("fits, boot line left alone"), "{note}");
    }
    // the card is below 4 GiB (Above 4G Decoding off)
    let mut pc = a520(256 * MIB);
    pc.bridge((0, 3, 1), (6, 6), (0xfce0_0000, 0xfcef_ffff), Some((0xd000_0000, 0xe01f_ffff)));
    pc.bar64((6, 0, 0), 0, 0xd000_0000, 256 * MIB);
    pc.bar64((6, 0, 0), 2, 0xe000_0000, 2 * MIB);
    let s = pc.see();
    assert_eq!(s.needs, []);
    assert!(pc.asked.is_empty());
    assert_eq!(with_places_above_4g(ARGS, &s, 0xcbf0_0000, &[], ECAM).0, ARGS);
    // nothing known about the memory: nothing is concluded from it
    assert_eq!(with_places_above_4g(ARGS, &a520(256 * MIB).see(), 0, &[], ECAM).0, ARGS);
}

#[test]
fn macos_may_move_the_other_devices() {
    // 0xaf000000-0xdfffffff, in it a device with 256 MiB: in the middle it leaves two holes of 256 MiB, but macOS can
    // move it to one end, and the small ones to 0xaf000000 (seen in QEMU). With a second one there is no room, wherever they lie
    let mut pc = a520(256 * MIB);
    pc.bridge((0, 1, 3), (7, 7), (0xc000_0000, 0xcfff_ffff), None);
    let s = pc.see();
    let ecam = (0xe000_0000, 0xefff_ffff);
    let (line, note) = with_places_above_4g(ARGS, &s, 0xaf00_0000, &[], ecam);
    assert_eq!(line, ARGS, "{note}");
    // a card that needs 256 MiB and no more: the last large piece would do, but macOS puts the small devices there first
    // (an Arc in QEMU: main's boot line and a still picture)
    let ram_end = 0xb000_0000;
    let mut arc = Pc::default();
    arc.bridge((0, 1, 0), (1, 1), (0xd000_0000, 0xd11f_ffff), Some((0x8_0000_0000, 0x8_0fff_ffff)));
    arc.device((1, 0, 0), 0x56a0_8086, 0x030000);
    arc.bar64((1, 0, 0), 2, 0x8_0000_0000, 256 * MIB);
    arc.bridge((0, 1, 3), (7, 7), (0xc000_0000, 0xcfff_ffff), None);
    arc.bridge((0, 1, 4), (8, 8), (0xb000_0000, 0xbfff_ffff), None);
    let (line, note) = with_places_above_4g(ARGS, &arc.see(), ram_end, &[], ecam);
    assert!(note.contains("needs 256 MiB") && line.contains("npci=0x1000"), "{note}");
    pc.bridge((0, 1, 4), (8, 8), (0xb000_0000, 0xbfff_ffff), None);
    let (line, note) = with_places_above_4g(ARGS, &pc.see(), 0xb000_0000, &[], ecam);
    assert!(line.contains("npci=0x1000"), "{note}");
}

#[test]
fn devices_the_firmware_had_no_room_for_count_too() {
    // as OVMF leaves it when a second device with 256 MiB does not fit: decode off, the bridge's window without it
    let mut pc = a520(4 * GIB);
    pc.bridge((0, 3, 1), (6, 6), (0xd000_0000, 0xd01f_ffff), Some((0x8_0000_0000, 0x9_001f_ffff)));
    pc.bridge((0, 1, 2), (1, 1), (0xc000_0000, 0xcfff_ffff), None);
    pc.bridge((0, 1, 3), (2, 2), (0xd020_0000, 0xd03f_ffff), None);
    pc.device((2, 0, 0), 0x0001_1af4, 0x058000);
    pc.set((2, 0, 0), 4, 0);
    pc.set((2, 0, 0), 0x10, 0xf000_0000);
    pc.sizes.insert(((2, 0, 0), 0x10), 256 * MIB);
    assert_eq!(pc.see().homeless, [256 * MIB]);
    let reserved = [(0xaef0_0000, 0xaeff_ffff), (0xe000_0000, 0xefff_ffff), (0xfec0_0000, 0xffff_ffff)];
    for ram_end in [0xaef0_0000, 0xaf00_0000] {
        let (line, note) = with_places_above_4g(ARGS, &pc.see(), ram_end, &reserved, (0xe000_0000, 0xefff_ffff));
        assert!(line.contains("npci=0x1000"), "{note}");
    }
}

#[test]
fn a_reserved_entry_over_the_pci_window_is_no_memory() {
    let mut s = a520(256 * MIB).see();
    // 0xd0000000 up: room for the card, but the firmware lists all of it as reserved
    let all = [(0xcc00_0000, 0xffff_ffff)];
    assert_eq!(with_places_above_4g(ARGS, &s, 0xcc00_0000, &all, ECAM).0, ARGS);
    s.taken.clear();
    assert_ne!(with_places_above_4g(ARGS, &s, 0xcc00_0000, &all, ECAM).0, ARGS);
}

#[test]
fn the_boot_argument_decides_and_a_changed_line_stays() {
    let s = a520(256 * MIB).see();
    let off = format!("{ARGS} anxpci64=0");
    assert_eq!(with_places_above_4g(&off, &s, RAM_END, &RESERVED, ECAM).0, off);
    let on = format!("{ARGS} anxpci64=1");
    let none = Pc::default().see();
    assert!(with_places_above_4g(&on, &none, RAM_END, &RESERVED, ECAM).0.contains("npci=0x1000"));
    for own in ["-v dart=0", "-v npci=0x2000", "-v npci=0x1000"] {
        assert_eq!(with_places_above_4g(own, &s, RAM_END, &RESERVED, ECAM).0, own);
    }
}

#[test]
fn counts_all_that_shares_the_root_port_window() {
    // an RX 6800 behind its own switch with Resize BAR on: 256 MiB after the shrink, and 256 MiB of doorbells
    let mut pc = Pc::default();
    let window = Some((0xf8_0000_0000, 0xfc_0fff_ffff));
    pc.bridge((0, 3, 1), (0x0b, 0x0d), (0xfca0_0000, 0xfccf_ffff), window);
    pc.bridge((0x0b, 0, 0), (0x0c, 0x0d), (0xfca0_0000, 0xfcbf_ffff), window);
    pc.bridge((0x0c, 0, 0), (0x0d, 0x0d), (0xfca0_0000, 0xfcbf_ffff), window);
    let card = (0x0d, 0, 0);
    pc.device(card, 0x73bf_1002, 0x030000);
    pc.bar64(card, 0, 0xf8_0000_0000, 16 * GIB);
    pc.bar64(card, 2, 0xfc_0000_0000, 256 * MIB);
    pc.rebar(card, &[(0, 0x0007_f000, 16 * GIB), (2, 0x0000_1fe0, 256 * MIB)]);
    let s = pc.see();
    assert_eq!(s.needs, [Need { card, size: 512 * MIB, align: 256 * MIB }]);
    assert_eq!(s.taken, [(0xfca0_0000, 0xfccf_ffff)], "the root port's window, not those behind it again");
    // an Arc: the switch's upstream port has 8 MiB in the same window
    let mut pc = Pc::default();
    pc.bridge((0, 1, 0), (1, 3), (0xb900_0000, 0xba0f_ffff), Some((0xbf_e000_0000, 0xbf_f07f_ffff)));
    pc.bridge((1, 0, 0), (2, 3), (0xb900_0000, 0xba0f_ffff), Some((0xbf_e000_0000, 0xbf_efff_ffff)));
    pc.bar64((1, 0, 0), 0, 0xbf_f000_0000, 8 * MIB);
    pc.bridge((2, 1, 0), (3, 3), (0xb900_0000, 0xb9ff_ffff), Some((0xbf_e000_0000, 0xbf_efff_ffff)));
    pc.device((3, 0, 0), 0x56a5_8086, 0x030000);
    pc.set((3, 0, 0), 0x10, 0xb900_0004);
    pc.bar64((3, 0, 0), 2, 0xbf_e000_0000, 256 * MIB);
    assert_eq!(pc.see().needs, [Need { card: (3, 0, 0), size: 264 * MIB, align: 256 * MIB }]);
}

#[test]
fn a_bar_that_stays_too_large_is_named() {
    // a card with a fixed 16 GiB BAR
    let mut pc = a520(256 * MIB);
    pc.bar64((6, 0, 0), 0, 0x8_0000_0000, 16 * GIB);
    pc.set((6, 0, 0), 0x100, 0);
    let s = pc.see();
    assert_eq!(s.too_large, [((6, 0, 0), 0, 0x8_0000_0000, 16 * GIB)]);
    assert_eq!(with_places_above_4g(ARGS, &s, RAM_END, &RESERVED, ECAM).0, ARGS);
    // graphics in the processor: its BARs have places of their own, and no root port
    let mut pc = Pc::default();
    pc.device((0, 2, 0), 0x9a49_8086, 0x030000);
    pc.bar64((0, 2, 0), 0, 0x60_0000_0000, 16 * MIB);
    pc.bar64((0, 2, 0), 2, 0x40_0000_0000, 256 * MIB);
    let need = |size| Need { card: (0, 2, 0), size, align: size };
    assert_eq!(pc.see().needs, [need(16 * MIB), need(256 * MIB)]);
}

#[test]
fn finds_places_as_large_and_as_aligned_as_needed() {
    assert_eq!(holes(0xe000_0000, &[ECAM, (0xf900_0000, 0xf9ff_ffff)]), [
        (0xe000_0000, 0xefff_ffff),
        (0xf800_0000, 0xf8ff_ffff),
        (0xfa00_0000, 0xfebf_ffff)
    ]);
    let need = |size, align| Need { card: (1, 0, 0), size, align };
    let one = need(256 * MIB, 256 * MIB);
    assert!(fits(&[one], 0xe000_0000, &[ECAM]));
    // 256 MiB are free, but not at a multiple of 256 MiB
    assert!(!fits(&[one], 0xd800_0000, &[(0xe800_0000, 0xffff_ffff)]));
    // two cards, one place
    assert!(!fits(&[one, one], 0xe000_0000, &[ECAM]));
    assert!(fits(&[need(32 * MIB, 32 * MIB), one], 0xe000_0000, &[ECAM]));
}

#[test]
fn a_bar_is_sized_with_decode_off_and_put_back() {
    struct Bar(HashMap<u16, u32>, bool);
    impl Config for Bar {
        fn read32(&mut self, off: u16) -> u32 {
            self.0[&off]
        }
        fn write32(&mut self, off: u16, v: u32) {
            if off != 4 {
                self.1 |= self.0[&4] & 2 != 0;
            }
            self.0.insert(off, if off == 0x18 { v & 0xffe0_0000 | 0xc } else { v });
        }
    }
    let mut b = Bar(HashMap::from([(4, 0x0010_0007), (0x18, 0x1000_000c), (0x1c, 8)]), false);
    assert_eq!(size_bar(&mut b, 0x18), 2 * MIB);
    assert!(!b.1, "written while the card answered to it");
    assert_eq!((b.0[&0x18], b.0[&0x1c], b.0[&4]), (0x1000_000c, 8, 7));
    // a 32-bit BAR: the next register is another one and stays untouched
    struct Bar32(HashMap<u16, u32>);
    impl Config for Bar32 {
        fn read32(&mut self, off: u16) -> u32 {
            self.0[&off]
        }
        fn write32(&mut self, off: u16, v: u32) {
            self.0.insert(off, if off == 0x10 { v & 0xf000_0000 } else { v });
        }
    }
    let mut b = Bar32(HashMap::from([(4, 0), (0x10, 0xf000_0000)]));
    assert_eq!(size_bar(&mut b, 0x10), 256 * MIB);
    assert_eq!(b.0, HashMap::from([(4, 0), (0x10, 0xf000_0000)]));
}
