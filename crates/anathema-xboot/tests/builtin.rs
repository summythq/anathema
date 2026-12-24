use anathema_xboot::builtin::{choose, port, wanted, Place, Port};
use anathema_xboot::dt::start_drive_node;

const ROOT: &[u8] = &[2, 1, 12, 0, 0xd0, 0x41, 0x03, 0x0a, 0, 0, 0, 0];

fn pci(dev: u8, func: u8) -> Vec<u8> {
    vec![1, 1, 6, 0, func, dev]
}
fn nvme() -> Vec<u8> {
    [&[3, 23, 16, 0, 1, 0, 0, 0][..], &[0; 8]].concat()
}
fn sata(port: u8) -> Vec<u8> {
    vec![3, 18, 10, 0, port, 0, 0xff, 0xff, 0, 0]
}
fn usb(port: u8) -> Vec<u8> {
    vec![3, 5, 6, 0, port, 0]
}
fn partition(n: u8) -> Vec<u8> {
    [&[4, 1, 42, 0, n][..], &[0; 37]].concat()
}
fn path(nodes: &[Vec<u8>]) -> Vec<u8> {
    [ROOT, &nodes.concat()].concat()
}
/// A drive with a boot partition and an APFS or other second partition, as the firmware lists it.
fn drive(nodes: &[Vec<u8>], apfs: bool) -> Vec<(Vec<u8>, bool)> {
    let d = path(nodes);
    vec![(d.clone(), false), ([&d[..], &partition(1)].concat(), false), ([&d[..], &partition(2)].concat(), apfs)]
}
fn fixed(_: &[u8]) -> Option<Port> {
    Some(Port::Fixed)
}

#[test]
fn the_start_drive_is_chosen_behind_every_bridge_on_its_way() {
    // PciRoot(0)/Pci(0x1d,0)/Pci(0,0)/Pci(4,1)/NVMe: two bridges
    let parts = drive(&[pci(0x1d, 0), pci(0, 0), pci(4, 1), nvme()], true);
    let mut asked = Vec::new();
    let got = choose(&parts[1].0, &parts, |b| {
        asked.push(b.to_vec());
        Some(Port::Fixed)
    });
    assert_eq!(got.unwrap(), Place { first: path(&[pci(0x1d, 0)]), hops: vec![0x1d, 0, 0, 0, 4, 1] });
    // the bridges are asked, the drive's own controller is not
    assert_eq!(asked, [path(&[pci(0x1d, 0)]), path(&[pci(0x1d, 0), pci(0, 0)])]);
    // straight on the root bus, as in QEMU: nothing to ask
    let parts = drive(&[pci(3, 0), nvme()], true);
    assert_eq!(choose(&parts[1].0, &parts, |_| panic!()).unwrap(), Place { first: path(&[pci(3, 0)]), hops: vec![3, 0] });
}

#[test]
fn a_bridge_that_can_be_plugged_or_not_read_leaves_the_drive_external() {
    let parts = drive(&[pci(7, 0), pci(0, 0), pci(1, 0), nvme()], true);
    for (at, what) in [(0, Some(Port::HotPlug)), (1, Some(Port::Thunderbolt)), (1, Some(Port::HotPlug)), (0, None), (1, None)] {
        let mut n = 0;
        let got = choose(&parts[1].0, &parts, |_| {
            n += 1;
            if n - 1 == at { what } else { Some(Port::Fixed) }
        });
        assert!(got.is_err(), "bridge {at}: {what:?}");
    }
}

#[test]
fn of_two_equal_drives_only_the_one_started_from() {
    let (a, b) = ([pci(0x1c, 0), pci(0, 0), nvme()], [pci(0x1c, 4), pci(0, 0), nvme()]);
    let parts = [drive(&a, true), drive(&b, true)].concat();
    let own = [&path(&b)[..], &partition(1)].concat();
    assert_eq!(choose(&own, &parts, fixed).unwrap().hops, [0x1c, 4, 0, 0]);
    // the same with the list the other way round
    let parts: Vec<_> = parts.into_iter().rev().collect();
    assert_eq!(choose(&own, &parts, fixed).unwrap().hops, [0x1c, 4, 0, 0]);
}

#[test]
fn no_drive_is_chosen_when_it_is_not_known_or_not_macos_own() {
    let mac = drive(&[pci(2, 0), nvme()], true);
    let windows = drive(&[pci(1, 0), nvme()], false);
    let all = [windows.clone(), mac.clone()].concat();
    // the loader on the boot partition of the Windows drive beside it
    assert!(choose(&windows[1].0, &all, fixed).unwrap_err().contains("another drive"));
    // no path at all, a path cut short, a node without length, nothing but the root
    let own = &mac[1].0;
    for bad in [&[][..], &own[..ROOT.len() + 3], &own[..ROOT.len() + 9], &[ROOT, &[1, 1, 0, 0]].concat(), ROOT] {
        assert!(choose(bad, &all, fixed).is_err(), "{bad:x?}");
    }
    // the drive is not among those the firmware shows
    assert!(choose(own, &windows, fixed).is_err());
}

#[test]
fn only_nvme_is_chosen() {
    let vmd = vec![1, 4, 20, 0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16];
    for nodes in [
        vec![pci(0x14, 0), usb(3)],
        vec![pci(0x14, 0), usb(3), nvme()],
        vec![pci(0x17, 0), sata(0)],
        // Intel RST/VMD: the drive is not a device on the PCI bus macOS sees
        vec![pci(0x0e, 0), vmd, pci(0, 0), nvme()],
        vec![nvme()],
    ] {
        let parts = drive(&nodes, true);
        assert!(choose(&parts[1].0, &parts, fixed).unwrap_err().contains("not an NVMe drive"), "{nodes:x?}");
    }
}

/// Config space of a bridge: a power management capability, then PCI Express with these slot capabilities.
fn bridge(slot: Option<u32>, extended: &[(u16, u32)]) -> impl Fn(u16) -> Option<u32> {
    let mut words = vec![(4u16, 1u32 << 20), (0x34, 0x40), (0x40, 0x4801), (0x48, 0x0042_0010), (0x5c, slot.unwrap_or(0x60))];
    if slot.is_some() {
        words[3].1 |= 1 << 24;
    }
    words.extend_from_slice(extended);
    move |at| Some(words.iter().find(|w| w.0 == at).map_or(0, |w| w.1))
}

#[test]
fn ports_for_plugging_are_told_by_the_bridge() {
    assert_eq!(port(bridge(Some(0x0004_0000), &[])), Some(Port::Fixed));
    assert_eq!(port(bridge(Some(0x0004_0040), &[])), Some(Port::HotPlug));
    assert_eq!(port(bridge(Some(0x20), &[])), Some(Port::HotPlug));
    // no slot: the slot capabilities mean nothing
    assert_eq!(port(bridge(None, &[])), Some(Port::Fixed));
    // AER, then Intel's Thunderbolt capability; another vendor's one is none
    let aer = (0x100, 0x2001_0001);
    assert_eq!(port(bridge(None, &[aer, (0x200, 0x0001_000b), (0x204, 0x1234)])), Some(Port::Thunderbolt));
    assert_eq!(port(bridge(None, &[aer, (0x200, 0x0001_000b), (0x204, 0x1235)])), Some(Port::Fixed));
    // no capabilities at all
    assert_eq!(port(|_| Some(0)), Some(Port::Fixed));
    // a list that runs in a circle ends
    assert_eq!(port(|at| Some(if at == 4 { 1 << 20 } else { 0x4040_4001 })), Some(Port::Fixed));
    // not readable, at once or only the extended part
    assert_eq!(port(|_| None), None);
    let b = bridge(None, &[]);
    assert_eq!(port(|at| if at < 0x100 { b(at) } else { None }), None);
}

#[test]
fn the_boot_argument_switches_it_off() {
    assert!(wanted("-v rd=uuid"));
    assert!(!wanted("-v anxinternal=0 rd=uuid"));
    assert!(wanted("anxinternal=0 anxinternal=1"));
    assert!(!wanted("anxinternal=1 anxinternal=0"));
}

#[test]
fn the_node_as_the_kext_reads_it() {
    let n = start_drive_node(0x40, &[0x1d, 0, 0, 0]);
    let word = |at: usize| u32::from_le_bytes(n[at..at + 4].try_into().unwrap());
    assert_eq!((word(0), word(4)), (2, 0));
    let second = 8 + 36 + "anathema-start-drive\0".len().next_multiple_of(4);
    assert!(n[second..].starts_with(b"pci-path\0"));
    assert_eq!(word(second + 32), 5);
    assert_eq!(n[second + 36..], [0x40, 0x1d, 0, 0, 0, 0, 0, 0]);
}
