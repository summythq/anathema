use anathema_xboot::rebar::{describe, find_ext_cap, shrink_bar1, Config, Outcome, TARGET};

/// A card's config space as the PCIe spec has it: BAR1 decodes the size in the resizable BAR control register, its
/// contents are lost when the size changes, and the size may only change with memory decode off.
struct Card {
    cfg: [u32; 1024],
    bar1_size: u64,
    ctl_at: Option<u16>,
    /// sizes the card takes (capability bits); a card that ignores the size field: false
    honours: bool,
    writes: Vec<(u16, u32)>,
    resized_with_decode_on: bool,
}

const GIB: u64 = 1 << 30;

impl Card {
    fn new(vendor: u16, class: u32) -> Card {
        let mut c = Card { cfg: [0; 1024], bar1_size: 256 << 20, ctl_at: None, honours: true, writes: Vec::new(), resized_with_decode_on: false };
        c.cfg[0] = 0x2d04 << 16 | vendor as u32;
        c.cfg[1] = 0x0010_0007;
        c.cfg[2] = class << 8 | 0xa1;
        c.cfg[0x14 / 4] = 0xc;
        c
    }
    /// The RTX 5060 Ti's chain: secondary PCIe 0x100, LTR 0x12c, resizable BAR 0x134 (64 MiB to 16 GiB), AER 0x1b8
    fn gb206(bar1: u64, size: u64) -> Card {
        let mut c = Card::new(0x10de, 0x030000);
        c.ext(0x100, 0x19, 0x12c);
        c.ext(0x12c, 0x18, 0x134);
        c.ext(0x134, 0x15, 0x1b8);
        c.ext(0x1b8, 0x01, 0);
        c.cfg[0x138 / 4] = 0x0007_fc00;
        c.ctl_at = Some(0x13c);
        c.set_size(size);
        c.cfg[0x13c / 4] |= 1 | 1 << 5;
        c.cfg[0x14 / 4] = bar1 as u32 | 0xc;
        c.cfg[0x18 / 4] = (bar1 >> 32) as u32;
        c
    }
    fn ext(&mut self, at: u16, id: u32, next: u32) {
        self.cfg[at as usize / 4] = next << 20 | 1 << 16 | id;
    }
    fn set_size(&mut self, size: u64) {
        let code = size.trailing_zeros() - 20;
        let at = self.ctl_at.unwrap() as usize / 4;
        self.cfg[at] = self.cfg[at] & !(0x3f << 8) | code << 8;
        self.bar1_size = size;
    }
    fn bar1(&self) -> u64 {
        (self.cfg[5] & !0xf) as u64 | (self.cfg[6] as u64) << 32
    }
}

impl Config for Card {
    fn read32(&mut self, off: u16) -> u32 {
        self.cfg[off as usize / 4]
    }
    fn write32(&mut self, off: u16, v: u32) {
        self.writes.push((off, v));
        let mask = !(self.bar1_size - 1);
        match off {
            4 => self.cfg[1] = self.cfg[1] & 0xffff_0000 | v & 0xffff,
            0x14 => self.cfg[5] = v & mask as u32 & !0xf | 0xc,
            0x18 => self.cfg[6] = v & (mask >> 32) as u32,
            o if Some(o) == self.ctl_at => {
                if !self.honours {
                    return;
                }
                if self.cfg[1] & 2 != 0 {
                    self.resized_with_decode_on = true;
                }
                let code = v >> 8 & 0x3f;
                if self.cfg[(o as usize - 4) / 4] >> (code + 4) & 1 != 0 {
                    self.set_size(1 << (20 + code));
                    // the spec leaves BAR1 undefined after a resize
                    self.cfg[5] = 0xc;
                    self.cfg[6] = 0;
                }
            }
            _ => self.cfg[off as usize / 4] = v,
        }
    }
}

#[test]
fn shrinks_a_16_gib_bar1_in_place() {
    let mut c = Card::gb206(0x8_0000_0000, 16 * GIB);
    let o = shrink_bar1(&mut c, Some((0x8_0000_0000, 1920 * 1080 * 4)));
    assert_eq!(
        o,
        Outcome::Shrunk { base: 0x8_0000_0000, from: 16 * GIB, control_before: 0x0e21, control_after: 0x0821, command: 7 }
    );
    assert_eq!(c.bar1_size, TARGET);
    assert_eq!(c.bar1(), 0x8_0000_0000);
    assert_eq!(c.cfg[1] & 0xffff, 7);
    assert!(!c.resized_with_decode_on);
    assert!(describe(&o).contains("16 GiB -> 256 MiB at 0x800000000"), "{}", describe(&o));
}

#[test]
fn shrinks_2_and_32_gib_but_not_256_mib() {
    let mut c = Card::gb206(0x10_0000_0000, 2 * GIB);
    assert!(matches!(shrink_bar1(&mut c, None), Outcome::Shrunk { from, .. } if from == 2 * GIB));
    // a 32 GiB BAR1 (RTX PRO 4000): capability up to 32 GiB
    let mut c = Card::gb206(0x40_0000_0000, 16 * GIB);
    c.cfg[0x138 / 4] |= 1 << 19;
    c.set_size(32 * GIB);
    assert!(matches!(shrink_bar1(&mut c, None), Outcome::Shrunk { from, .. } if from == 32 * GIB));
    let mut c = Card::gb206(0xe000_0000, 256 << 20);
    assert_eq!(shrink_bar1(&mut c, None), Outcome::AlreadySmall(256 << 20));
    assert!(c.writes.is_empty());
}

#[test]
fn leaves_other_cards_alone() {
    // AMD display card with the same capability
    let mut amd = Card::gb206(0x8_0000_0000, 16 * GIB);
    amd.cfg[0] = 0x7480_1002;
    assert_eq!(shrink_bar1(&mut amd, None), Outcome::NotNvidiaDisplay);
    // the NVIDIA card's HD audio function
    let mut audio = Card::gb206(0x8_0000_0000, 16 * GIB);
    audio.cfg[2] = 0x0403_00a1;
    assert_eq!(shrink_bar1(&mut audio, None), Outcome::NotNvidiaDisplay);
    // Turing: no resizable BAR capability
    let mut turing = Card::new(0x10de, 0x030000);
    turing.ext(0x100, 0x02, 0x420);
    turing.ext(0x420, 0x01, 0);
    assert_eq!(shrink_bar1(&mut turing, None), Outcome::NoRebarCap);
    for c in [&amd, &audio, &turing] {
        assert!(c.writes.is_empty());
    }
}

#[test]
fn refuses_what_it_cannot_shrink_safely() {
    // the boot framebuffer lies past 256 MiB
    let mut c = Card::gb206(0x8_0000_0000, 16 * GIB);
    let o = shrink_bar1(&mut c, Some((0x8_1000_0000, 0x80_0000)));
    assert_eq!(o, Outcome::FramebufferBeyond { size: 16 * GIB, fb_end: 0x1080_0000 });
    // a framebuffer elsewhere (another card) does not matter
    let mut other = Card::gb206(0x8_0000_0000, 16 * GIB);
    assert!(matches!(shrink_bar1(&mut other, Some((0x8000_0000, 0x80_0000))), Outcome::Shrunk { .. }));
    // 256 MiB not offered
    let mut d = Card::gb206(0x8_0000_0000, 16 * GIB);
    d.cfg[0x138 / 4] &= !(1 << 12);
    assert!(matches!(shrink_bar1(&mut d, None), Outcome::NoTargetSize { .. }));
    // no address, or one that does not fit the size the capability says
    let mut e = Card::gb206(0, 16 * GIB);
    assert_eq!(shrink_bar1(&mut e, None), Outcome::Unassigned(16 * GIB));
    let mut f = Card::gb206(0x8_0000_0000, 16 * GIB);
    f.cfg[6] = 0x9;
    assert!(matches!(shrink_bar1(&mut f, None), Outcome::Misaligned { .. }));
    // BAR1 is a 32-bit BAR
    let mut g = Card::gb206(0x8_0000_0000, 16 * GIB);
    g.cfg[5] = 0xe000_0008;
    assert_eq!(shrink_bar1(&mut g, None), Outcome::Bar1Type(0xe000_0008));
    for c in [&c, &d, &e, &f, &g] {
        assert!(c.writes.is_empty(), "{:x?}", c.writes);
    }
}

#[test]
fn a_card_that_ignores_the_size_is_put_back() {
    let mut c = Card::gb206(0x8_0000_0000, 16 * GIB);
    c.honours = false;
    let o = shrink_bar1(&mut c, None);
    assert_eq!(
        o,
        Outcome::Failed { from: 16 * GIB, control_after: 0x0e21, bar_size: 16 * GIB, base_after: 0x8_0000_0000, restored: true }
    );
    assert_eq!(c.bar1(), 0x8_0000_0000);
    assert_eq!(c.cfg[1] & 0xffff, 7);
}

#[test]
fn finds_bar1_in_a_later_entry() {
    // entry 0 for BAR0, entry 1 for BAR1
    let mut c = Card::gb206(0x8_0000_0000, 16 * GIB);
    c.cfg[0x13c / 4] = 2 << 5 | 8 << 8;
    c.cfg[0x140 / 4] = 0x0007_fc00;
    c.ctl_at = Some(0x144);
    c.cfg[0x144 / 4] = 1;
    c.set_size(16 * GIB);
    c.cfg[0x138 / 4] = 0x0000_1000;
    assert!(matches!(shrink_bar1(&mut c, None), Outcome::Shrunk { .. }));
    assert_eq!(c.cfg[0x13c / 4], 2 << 5 | 8 << 8);
}

#[test]
fn extended_capability_walk_stops_on_loops_and_ends() {
    let mut c = Card::new(0x10de, 0x030000);
    assert_eq!(find_ext_cap(&mut c, 0x15), None);
    c.ext(0x100, 0x01, 0x100);
    assert_eq!(find_ext_cap(&mut c, 0x15), None);
    c.ext(0x100, 0x01, 0x40);
    assert_eq!(find_ext_cap(&mut c, 0x15), None);
    c.ext(0x100, 0x01, 0x200);
    c.ext(0x200, 0x15, 0);
    assert_eq!(find_ext_cap(&mut c, 0x15), Some(0x200));
}
