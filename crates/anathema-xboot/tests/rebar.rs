use anathema_xboot::rebar::{describe, entries, find_ext_cap, shrink, Config, Entry, Outcome, TARGET};

const MIB: u64 = 1 << 20;
const GIB: u64 = 1 << 30;

/// A resizable BAR: number, sizes offered (capability register), size now
#[derive(Clone, Copy)]
struct Bar {
    n: u8,
    sizes: u32,
    size: u64,
}

/// A card's config space as the PCIe spec has it: a BAR decodes the size in its resizable BAR control register, its
/// contents are lost when the size changes, and the size may only change with memory decode off.
struct Card {
    cfg: Vec<u32>,
    cap: u16,
    bars: Vec<Bar>,
    /// false: the card ignores the size field
    honours: bool,
    writes: Vec<(u16, u32)>,
    resized_with_decode_on: bool,
}

/// The register's bits for a range of sizes, both ends included
fn sizes(from: u64, to: u64) -> u32 {
    (from.trailing_zeros()..=to.trailing_zeros()).fold(0, |m, n| m | 1 << (n - 20 + 4))
}

impl Card {
    /// `chain`: the extended capability list as (offset, id), `bars`: the capability's entries with their addresses
    fn new(id: u32, class: u32, chain: &[(u16, u32)], bars: &[(Bar, u64)]) -> Card {
        let mut cfg = vec![0; 1024];
        cfg[0] = id;
        cfg[1] = 0x0010_0007;
        cfg[2] = class << 8 | 0xc0;
        cfg[3] = 0x0080_0000;
        for (i, &(at, id)) in chain.iter().enumerate() {
            let next = chain.get(i + 1).map_or(0, |n| n.0 as u32);
            cfg[at as usize / 4] = next << 20 | 1 << 16 | id;
        }
        let cap = chain.iter().find(|c| c.1 == 0x15).map_or(0, |c| c.0);
        for (i, (b, at)) in bars.iter().enumerate() {
            let e = cap as usize / 4 + 1 + 2 * i;
            cfg[e] = b.sizes;
            let count = if i == 0 { (bars.len() as u32) << 5 } else { 0 };
            cfg[e + 1] = (b.size.trailing_zeros() - 20) << 8 | count | b.n as u32;
            cfg[4 + b.n as usize] = *at as u32 | if b.n % 2 == 0 && id & 0xffff == 0x10de { 0 } else { 0xc };
            if cfg[4 + b.n as usize] & 4 != 0 {
                cfg[5 + b.n as usize] = (at >> 32) as u32;
            }
        }
        Card { cfg, cap, bars: bars.iter().map(|b| b.0).collect(), honours: true, writes: Vec::new(), resized_with_decode_on: false }
    }
    /// RTX 5060 Ti, from the card (lspci): one entry, BAR1, 64 MiB to 16 GiB
    fn gb206(bar1: u64, size: u64) -> Card {
        let chain = [(0x100, 0x19), (0x12c, 0x18), (0x134, 0x15), (0x140, 0x24), (0x1b8, 0x01)];
        Card::new(0x2d04_10de, 0x030000, &chain, &[(Bar { n: 1, sizes: sizes(64 * MIB, 16 * GIB), size }, bar1)])
    }
    /// An Ampere or Ada laptop card (linuxhw/LsPCI): three entries, BAR0 and BAR3 with one size each
    fn ampere(bar1: u64, size: u64) -> Card {
        let e = [
            (Bar { n: 0, sizes: sizes(16 * MIB, 16 * MIB), size: 16 * MIB }, 0xfb00_0000),
            (Bar { n: 1, sizes: sizes(64 * MIB, 8 * GIB), size }, bar1),
            (Bar { n: 3, sizes: sizes(32 * MIB, 32 * MIB), size: 32 * MIB }, bar1 + size),
        ];
        Card::new(0x25a2_10de, 0x030000, &[(0x100, 0x02), (0x420, 0x01), (0xbb0, 0x15)], &e)
    }
    /// RX 6800/6900 on a B550 board with Resize BAR on (linuxhw/LsPCI): BAR0 16 GiB, BAR2 (doorbells) 256 MiB
    fn navi21() -> Card {
        let chain = [(0x100, 0x0b), (0x150, 0x01), (0x200, 0x15), (0x240, 0x04), (0x270, 0x19), (0x2a0, 0x0d)];
        let e = [
            (Bar { n: 0, sizes: sizes(256 * MIB, 16 * GIB), size: 16 * GIB }, 0xf8_0000_0000),
            (Bar { n: 2, sizes: sizes(2 * MIB, 256 * MIB), size: 256 * MIB }, 0xfc_0000_0000),
        ];
        Card::new(0x73bf_1002, 0x030000, &chain, &e)
    }
    /// Radeon 550 (Lexa, Polaris 12) on a B550M board (linuxhw/LsPCI): one entry, BAR0 up to 4 GiB; BAR2 is fixed
    fn lexa(bar0: u64, size: u64) -> Card {
        let chain = [(0x100, 0x0b), (0x150, 0x01), (0x200, 0x15), (0x270, 0x19), (0x2a0, 0x0d)];
        let mut c = Card::new(0x699f_1002, 0x030000, &chain, &[(Bar { n: 0, sizes: sizes(256 * MIB, 4 * GIB), size }, bar0)]);
        c.cfg[6] = 0xe000_000c;
        c
    }
    /// Arc A380 (bugzilla.redhat.com 2192989): one entry, BAR2, 256 MiB to 8 GiB, capability at 0x420
    fn arc(bar2: u64, size: u64) -> Card {
        let e = [(Bar { n: 2, sizes: sizes(256 * MIB, 8 * GIB), size }, bar2)];
        let mut c = Card::new(0x56a5_8086, 0x030000, &[(0x100, 0x0b), (0x420, 0x15)], &e);
        // BAR0: 16 MiB of registers, 64-bit, not prefetchable
        c.cfg[4] = 0xb900_0004;
        c
    }
    fn ctl(&self, i: usize) -> usize {
        self.cap as usize / 4 + 2 + 2 * i
    }
    fn addr(&self, n: usize) -> u64 {
        (self.cfg[4 + n] & !0xf) as u64 | (self.cfg[5 + n] as u64) << 32
    }
    fn size(&self, n: u8) -> u64 {
        self.bars.iter().find(|b| b.n == n).unwrap().size
    }
    /// What the loader does with the card
    fn run(&mut self, fb: Option<(u64, u64)>) -> Vec<(u8, Outcome)> {
        entries(self).unwrap_or_default().into_iter().map(|e| (e.bar, shrink(self, e, fb))).collect()
    }
}

impl Config for Card {
    fn read32(&mut self, off: u16) -> u32 {
        self.cfg[off as usize / 4]
    }
    fn write32(&mut self, off: u16, v: u32) {
        self.writes.push((off, v));
        let i = off as usize / 4;
        if i == 1 {
            self.cfg[1] = self.cfg[1] & 0xffff_0000 | v & 0xffff;
            return;
        }
        for k in 0..self.bars.len() {
            let (b, at) = (self.bars[k], 4 + self.bars[k].n as usize);
            let mask = !(b.size - 1);
            if i == at {
                self.cfg[i] = v & mask as u32 & !0xf | self.cfg[i] & 0xf;
                return;
            }
            if i == at + 1 && self.cfg[at] & 4 != 0 {
                self.cfg[i] = v & (mask >> 32) as u32;
                return;
            }
            if i == self.ctl(k) {
                let code = v >> 8 & 0x3f;
                if self.honours && b.sizes >> (code + 4) & 1 != 0 {
                    self.resized_with_decode_on |= self.cfg[1] & 2 != 0;
                    self.cfg[i] = self.cfg[i] & !(0x3f << 8) | code << 8;
                    self.bars[k].size = 1 << (20 + code);
                    // the spec leaves the BAR undefined after a resize
                    self.cfg[at] &= 0xf;
                    self.cfg[at + 1] = 0;
                }
                return;
            }
        }
        panic!("write to {off:#x}, which is no resizable BAR's register");
    }
}

const FB: u64 = 1920 * 1080 * 4;

#[test]
fn shrinks_an_nvidia_bar1_in_place() {
    let mut c = Card::gb206(0x8_0000_0000, 16 * GIB);
    let o = c.run(Some((0x8_0000_0000, FB)));
    assert_eq!(
        o,
        [(1, Outcome::Shrunk { base: 0x8_0000_0000, from: 16 * GIB, to: TARGET, control_before: 0x0e21, control_after: 0x0821, command: 7 })]
    );
    assert_eq!((c.size(1), c.addr(1), c.cfg[1] & 0xffff), (TARGET, 0x8_0000_0000, 7));
    assert!(!c.resized_with_decode_on);
    let text = describe(1, &o[0].1);
    assert!(text.starts_with("BAR1 16 GiB -> 256 MiB at 0x800000000"), "{text}");
}

#[test]
fn shrinks_an_nvidia_card_with_three_entries() {
    let mut c = Card::ampere(0x7c_0000_0000, 8 * GIB);
    let o = c.run(Some((0x7c_0000_0000, FB)));
    assert_eq!(o[0], (0, Outcome::SmallEnough(16 * MIB)));
    assert!(matches!(o[1], (1, Outcome::Shrunk { base: 0x7c_0000_0000, to: TARGET, .. })), "{o:x?}");
    assert_eq!(o[2], (3, Outcome::SmallEnough(32 * MIB)));
    assert_eq!((c.addr(1), c.addr(3)), (0x7c_0000_0000, 0x7e_0000_0000));
}

#[test]
fn shrinks_navi_bar0_and_leaves_its_doorbells() {
    let mut c = Card::navi21();
    let o = c.run(Some((0xf8_0000_0000, FB)));
    assert!(matches!(o[0], (0, Outcome::Shrunk { base: 0xf8_0000_0000, from, to: TARGET, .. }) if from == 16 * GIB), "{o:x?}");
    assert_eq!(o[1], (2, Outcome::SmallEnough(256 * MIB)));
    assert_eq!((c.size(0), c.addr(0)), (TARGET, 0xf8_0000_0000));
    assert_eq!((c.size(2), c.addr(2)), (256 * MIB, 0xfc_0000_0000));
    assert_eq!(c.cfg[1] & 0xffff, 7);
    assert!(!c.resized_with_decode_on);
}

#[test]
fn shrinks_a_polaris_card_with_one_entry() {
    for size in [2 * GIB, 4 * GIB] {
        let mut c = Card::lexa(0x8_0000_0000, size);
        let o = c.run(Some((0x8_0000_0000, FB)));
        assert!(matches!(o[..], [(0, Outcome::Shrunk { base: 0x8_0000_0000, from, to: TARGET, .. })] if from == size), "{o:x?}");
        assert_eq!((c.addr(0), c.cfg[6]), (0x8_0000_0000, 0xe000_000c));
    }
    let mut c = Card::lexa(0xd000_0000, 256 * MIB);
    assert_eq!(c.run(None), [(0, Outcome::SmallEnough(256 * MIB))]);
    assert!(c.writes.is_empty());
}

#[test]
fn shrinks_arc_bar2_and_leaves_its_registers() {
    let mut c = Card::arc(0xbe_0000_0000, 8 * GIB);
    let o = c.run(Some((0xbe_0000_0000, FB)));
    assert!(matches!(o[..], [(2, Outcome::Shrunk { base: 0xbe_0000_0000, to: TARGET, .. })]), "{o:x?}");
    assert_eq!((c.size(2), c.addr(2), c.cfg[4]), (TARGET, 0xbe_0000_0000, 0xb900_0004));
    // the size it has with Resize BAR off, as in the report
    let mut c = Card::arc(0xbf_e000_0000, 256 * MIB);
    assert_eq!(c.run(None), [(2, Outcome::SmallEnough(256 * MIB))]);
    assert!(c.writes.is_empty());
}

/// Prefetchable window of a bridge: registers 0x24 (base and limit), 0x28 and 0x2c (their upper halves)
fn window(r24: u32, upper_base: u32, upper_limit: u32) -> (u64, u64) {
    let base = (r24 & 0xfff0) as u64 | (upper_base as u64) << 16;
    let limit = (r24 >> 16 & 0xfff0) as u64 | (upper_limit as u64) << 16;
    (base << 16, (limit << 16) + 0xf_ffff)
}

#[test]
fn every_window_above_the_card_still_holds_its_bars() {
    // the RX 6800's path on that B550 board: root port 00:03.1, the card's own switch 0b:00.0 and 0c:00.0, all with
    // the window f800000000-fc0fffffff
    let path = [window(0x0ff1_0001, 0xf8, 0xfc); 3];
    assert_eq!(path[0], (0xf8_0000_0000, 0xfc_0fff_ffff));
    let mut c = Card::navi21();
    c.run(None);
    for n in [0, 2] {
        let (from, to) = (c.addr(n as usize), c.addr(n as usize) + c.size(n) - 1);
        assert!(path.iter().all(|w| w.0 <= from && to <= w.1), "BAR{n} {from:#x}-{to:#x}");
    }
    assert!(c.addr(0) + c.size(0) <= c.addr(2));
    // nothing but the command register, BAR0 and its control register was written: Card panics on anything else,
    // and the bridges are functions of their own, which shrink cannot reach
    assert!(c.writes.iter().all(|w| [4, 0x10, 0x14, 0x208].contains(&w.0)), "{:x?}", c.writes);
}

#[test]
fn shrinks_every_size_over_256_mib() {
    for size in [512 * MIB, GIB, 2 * GIB, 4 * GIB, 8 * GIB] {
        let mut c = Card::arc(0xbe_0000_0000, size);
        assert!(matches!(c.run(None)[0].1, Outcome::Shrunk { from, to: TARGET, .. } if from == size));
    }
    let mut c = Card::gb206(0xe000_0000, 256 * MIB);
    assert_eq!(c.run(None), [(1, Outcome::SmallEnough(256 * MIB))]);
    assert!(c.writes.is_empty());
    // a 32 GiB BAR1 (RTX PRO 4000), and the largest size the register can name
    let mut c = Card::gb206(0x40_0000_0000, 32 * GIB);
    assert!(matches!(c.run(None)[0].1, Outcome::Shrunk { from, .. } if from == 32 * GIB));
    c.cfg[0x13c / 4] |= 0x3f << 8;
    assert!(matches!(c.run(None)[0].1, Outcome::Misaligned { .. }));
}

#[test]
fn keeps_the_framebuffer_inside() {
    let at = 0xf8_0000_0000;
    // ends exactly at 256 MiB; past it: 512 MiB, then 1 GiB, which macOS takes too
    for (end, to) in [(256 * MIB, 256 * MIB), (256 * MIB + 1, 512 * MIB), (GIB, GIB)] {
        let mut c = Card::navi21();
        let o = c.run(Some((at + end - FB, FB)));
        assert!(matches!(o[0].1, Outcome::Shrunk { to: t, .. } if t == to), "{end:#x} {o:x?}");
        assert_eq!((c.size(0), c.addr(0)), (to, at));
    }
    let mut c = Card::navi21();
    assert_eq!(c.run(Some((at + GIB, FB)))[0].1, Outcome::FramebufferBeyond { size: 16 * GIB, fb_end: GIB + FB });
    assert!(c.writes.is_empty());
    // the sizes between are used only if the card offers them
    let mut c = Card::navi21();
    c.cfg[0x204 / 4] = sizes(256 * MIB, 256 * MIB) | sizes(2 * GIB, 16 * GIB);
    assert!(matches!(c.run(Some((at + 256 * MIB, FB)))[0].1, Outcome::FramebufferBeyond { .. }));
    assert!(c.writes.is_empty());
    // a framebuffer in another card, below or above, does not matter
    for other in [0x8000_0000, at + 16 * GIB] {
        assert!(matches!(Card::navi21().run(Some((other, FB)))[0].1, Outcome::Shrunk { to: TARGET, .. }));
    }
}

#[test]
fn leaves_everything_else_alone() {
    // same capability and sizes, but no display controller: an accelerator, the card's audio function, a bridge
    for class in [0x120000, 0x040300, 0x060400] {
        let mut c = Card::navi21();
        c.cfg[2] = class << 8;
        assert_eq!(c.run(None)[0].1, Outcome::NotDisplay, "{class:x}");
        assert!(c.writes.is_empty());
    }
    let mut c = Card::navi21();
    c.cfg[3] = 0x0081_0000;
    assert_eq!(c.run(None)[0].1, Outcome::NotDisplay);
    assert!(c.writes.is_empty());
    // no capability: Turing, or a card behind a conventional PCI bridge, whose extended space reads all ones
    let mut c = Card::new(0x2188_10de, 0x030000, &[(0x100, 0x02), (0x420, 0x01)], &[]);
    assert_eq!(entries(&mut c), None);
    c.cfg[0x40..].fill(u32::MAX);
    assert_eq!(entries(&mut c), None);
}

#[test]
fn refuses_what_it_cannot_shrink_safely() {
    let mut not_offered = Card::navi21();
    not_offered.cfg[0x204 / 4] = sizes(2 * GIB, 16 * GIB);
    let mut no_address = Card::navi21();
    no_address.cfg[4..6].copy_from_slice(&[0xc, 0]);
    let mut misaligned = Card::navi21();
    misaligned.cfg[5] = 0xf9;
    let mut bar32 = Card::navi21();
    bar32.cfg[4] = 0xe000_0008;
    let mut no_such_bar = Card::navi21();
    no_such_bar.cfg[0x208 / 4] |= 7;
    for (c, want) in [
        (&mut not_offered, Outcome::NoTargetSize { size: 16 * GIB, sizes: sizes(2 * GIB, 16 * GIB) }),
        (&mut no_address, Outcome::Unassigned(16 * GIB)),
        (&mut misaligned, Outcome::Misaligned { base: 0xf9_0000_0000, size: 16 * GIB }),
        (&mut bar32, Outcome::BarType(0xe000_0008)),
        (&mut no_such_bar, Outcome::BarType(0)),
    ] {
        assert_eq!(c.run(None)[0].1, want);
        assert!(c.writes.is_empty(), "{want:x?}");
    }
}

#[test]
fn a_card_that_ignores_the_size_is_put_back() {
    let mut c = Card::navi21();
    c.honours = false;
    let want = Outcome::Failed {
        from: 16 * GIB,
        to: TARGET,
        control_after: 0x0e40,
        bar_size: 16 * GIB,
        base_after: 0xf8_0000_0000,
        restored: true,
    };
    assert_eq!(c.run(None)[0].1, want);
    assert_eq!((c.addr(0), c.cfg[1] & 0xffff), (0xf8_0000_0000, 7));
}

#[test]
fn extended_capability_walk_stops_on_loops_and_ends() {
    let mut c = Card::new(0x73bf_1002, 0x030000, &[], &[]);
    assert_eq!(find_ext_cap(&mut c, 0x15), None);
    for (next, found) in [(0x100, None), (0x40, None), (0x200, Some(0x200))] {
        c.cfg[0x40] = next << 20 | 1 << 16 | 0x01;
        c.cfg[0x80] = 0x0001_0015;
        assert_eq!(find_ext_cap(&mut c, 0x15), found);
    }
    // a capability in the last dwords: its entries would be the next function's registers
    c.cfg[0x40] = 0xffc << 20 | 1 << 16 | 0x01;
    c.cfg[0x3ff] = 0x0001_0015;
    assert_eq!(entries(&mut c), Some(vec![]));
    c.cfg[0x40] = 0xff0 << 20 | 1 << 16 | 0x01;
    c.cfg[0x3fc] = 0x0001_0015;
    c.cfg[0x3fe] = 6 << 5;
    assert_eq!(entries(&mut c), Some(vec![Entry { bar: 0, ctl_at: 0xff8 }]));
}
