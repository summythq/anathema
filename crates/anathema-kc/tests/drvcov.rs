//! Matching semantics of the driver coverage check (src/drvcov), on hand-written personalities and inventories.

use anathema_kc::drvcov::catalog::{self, Catalog, Personality};
use anathema_kc::drvcov::inventory::{self, AcpiDev, PciDev, UsbDev, UsbInterface};
use anathema_kc::drvcov::matching::*;
use anathema_kc::drvcov::report::{self, Status};
use anathema_media::plist;

/// A catalog from one Info.plist body: `<key>Name</key><dict>…</dict>` pairs for IOKitPersonalities
fn kext(id: &str, personalities: &str) -> anathema_media::plist::Value {
    let text = format!(
        "<?xml version=\"1.0\"?><plist version=\"1.0\"><dict><key>CFBundleIdentifier</key><string>{id}</string>\
         <key>IOKitPersonalities</key><dict>{personalities}</dict></dict></plist>"
    );
    plist::parse(&text).unwrap()
}

fn catalog(kexts: &[(&str, &str)]) -> Catalog {
    let mut c = Catalog { label: "test".into(), ..Default::default() };
    for (id, p) in kexts {
        c.add_info(&kext(id, p));
    }
    c
}

fn one(p: &str) -> Personality {
    catalog(&[("com.example.k", p)]).personalities.remove(0)
}

fn pci(vendor: u16, device: u16, class: u32) -> PciDev {
    PciDev { bdf: "0000:00:02.0".into(), vendor, device, class, prog_if_known: true, ..Default::default() }
}

#[test]
fn strtoul_reads_like_c() {
    assert_eq!(strtoul16(b"0x8086", 0), (Some(0x8086), 6));
    assert_eq!(strtoul16(b"  \n\t1af4 ", 0), (Some(0x1af4), 8));
    assert_eq!(strtoul16(b"08010200&", 0), (Some(0x0801_0200), 8));
    // "0x" without digits: strtoul reads the 0 and stops at the x
    assert_eq!(strtoul16(b"0xz", 0), (Some(0), 1));
    assert_eq!(strtoul16(b"zz", 0), (None, 0));
    assert_eq!(strtoul16(b"", 0), (None, 0));
}

#[test]
fn match_keys_lists_and_masks() {
    let hd530 = 0x1912_8086;
    assert!(match_keys("0x19128086", hd530, 0xffff_ffff, 0));
    assert!(!match_keys("0x19168086", hd530, 0xffff_ffff, 0));
    // a list, also one split over lines the way some plists write it
    assert!(match_keys("0x19168086 0x19128086", hd530, 0xffff_ffff, 0));
    assert!(match_keys("0x19168086\n\t\t\t        0x19128086", hd530, 0xffff_ffff, 0));
    // vendor only
    assert!(match_keys("0x00008086&0x0000ffff", hd530, 0xffff_ffff, 0));
    assert!(match_keys("0x00008086 &0x0000ffff", hd530, 0xffff_ffff, 0));
    // RTL8125 family mask from AppleEthernetRL: 8124..8127
    assert!(match_keys("0x812410ec&0xfffcffff", 0x8126_10ec, 0xffff_ffff, 0));
    assert!(!match_keys("0x812410ec&0xfffcffff", 0x8168_10ec, 0xffff_ffff, 0));
    // the class default mask leaves the revision out
    assert!(match_keys("0x0c033000", 0x0c03_3031, 0xffff_ff00, 0));
    assert!(!match_keys("0x0c033000", 0x0c03_2031, 0xffff_ff00, 0));
    // no 0x, and a nine-digit mask that strtoul reads whole and the UInt32 cuts (AppleIntelLpssDmac)
    assert!(match_keys("08010200&0xfffffff00", 0x0801_0201, 0xffff_ff00, 0));
    // the first word that does not parse ends the list
    assert!(!match_keys("junk 0x19128086", hd530, 0xffff_ffff, 0));
    assert!(!match_keys("", hd530, 0xffff_ffff, 0));
    // ignored bits: the programming interface when the input lacks it
    assert!(match_keys("0x0c033000", 0x0c03_0000, 0xffff_ff00, 0xff00));
}

#[test]
fn pci_match_registers() {
    let mut d = pci(0x8086, 0x1912, 0x030000);
    d.subsystem = Some((0x1028, 0x06b9));
    let p = one("<key>A</key><dict><key>IOProviderClass</key><string>IOPCIDevice</string><key>IOPCIMatch</key><string>0x06b91028</string></dict>");
    // IOPCIMatch also tries the subsystem dword
    assert!(match_pci(0, &p, &d).is_some());
    let p = one("<key>A</key><dict><key>IOProviderClass</key><string>IOPCIDevice</string><key>IOPCIPrimaryMatch</key><string>0x06b91028</string></dict>");
    assert!(match_pci(0, &p, &d).is_none());
    let p = one("<key>A</key><dict><key>IOProviderClass</key><string>IOPCIDevice</string><key>IOPCISecondaryMatch</key><string>0x06b91028</string></dict>");
    assert!(match_pci(0, &p, &d).is_some());
    // all keys must match
    let p = one(
        "<key>A</key><dict><key>IOProviderClass</key><string>IOPCIDevice</string><key>IOPCIMatch</key><string>0x00008086&amp;0x0000ffff</string>\
         <key>IOPCIClassMatch</key><string>0x02000000&amp;0xffff0000</string></dict>",
    );
    assert!(match_pci(0, &p, &d).is_none());
    // another provider class never matches a PCI function
    let p = one("<key>A</key><dict><key>IOProviderClass</key><string>IOACPIPlatformDevice</string><key>IOPCIMatch</key><string>0x19128086</string></dict>");
    assert!(match_pci(0, &p, &d).is_none());
    // no device keys at all: not a driver for this device
    let p = one("<key>A</key><dict><key>IOProviderClass</key><string>IOPCIDevice</string></dict>");
    assert!(match_pci(0, &p, &d).is_none());
}

#[test]
fn wide_device_masks_are_maybe() {
    let xhci = pci(0x8086, 0xa12f, 0x0c0330);
    let lpss = one("<key>L</key><dict><key>IOProviderClass</key><string>IOPCIDevice</string><key>IOPCIMatch</key><string>0x80208086&amp;0xc230ffff</string></dict>");
    let h = match_pci(0, &lpss, &xhci).unwrap();
    assert_eq!(h.certainty, Certainty::Maybe);
    assert!(h.via.contains("probe() decides"));
    // vendor-wide on purpose
    let virtio = one("<key>V</key><dict><key>IOProviderClass</key><string>IOPCIDevice</string><key>IOPCIPrimaryMatch</key><string>0x00001af4&amp;0x0000FFFF</string></dict>");
    assert_eq!(match_pci(0, &virtio, &pci(0x1af4, 0x1041, 0x020000)).unwrap().certainty, Certainty::Yes);
    // the sure match is named first, the wide one stays in line behind it
    let c = catalog(&[(
        "k",
        "<key>L</key><dict><key>IOProviderClass</key><string>IOPCIDevice</string><key>IOClass</key><string>Lpss</string>\
         <key>IOPCIMatch</key><string>0x80208086&amp;0xc230ffff</string><key>IOProbeScore</key><integer>100</integer></dict>\
         <key>X</key><dict><key>IOProviderClass</key><string>IOPCIDevice</string><key>IOClass</key><string>Xhci</string>\
         <key>IOPCIClassMatch</key><string>0x0c033000</string></dict>",
    )]);
    let hits: Vec<Hit> = c.personalities.iter().enumerate().filter_map(|(i, p)| match_pci(i, p, &xhci)).collect();
    assert_eq!(c.personalities[winners(&hits, &c.personalities)[0].index].class, "Xhci");
}

#[test]
fn class_match_without_prog_if_is_maybe() {
    let mut d = pci(0x8086, 0xa12f, 0x0c0300);
    d.prog_if_known = false;
    let p = one("<key>X</key><dict><key>IOProviderClass</key><string>IOPCIDevice</string><key>IOPCIClassMatch</key><string>0x0c033000</string></dict>");
    let h = match_pci(0, &p, &d).unwrap();
    assert_eq!(h.certainty, Certainty::Maybe);
    d.prog_if_known = true;
    assert!(match_pci(0, &p, &d).is_none());
    d.class = 0x0c0330;
    assert_eq!(match_pci(0, &p, &d).unwrap().certainty, Certainty::Yes);
}

#[test]
fn pci_name_matching() {
    let mut d = pci(0x8086, 0xa102, 0x010601);
    d.subsystem = Some((0x1028, 0x06b9));
    let names: Vec<String> = pci_names(&d).into_iter().map(|n| n.0).collect();
    assert_eq!(names, ["pci8086,a102", "pci1028,6b9", "pci8086,a102", "pciclass,010601"]);
    let p = one(
        "<key>N</key><dict><key>IOProviderClass</key><string>IOPCIDevice</string>\
         <key>IONameMatch</key><array><string>pci8086,9d03</string><string>pci8086,a102</string></array></dict>",
    );
    assert!(match_pci(0, &p, &d).is_some());
    // a trailing * matches a prefix
    let p = one("<key>N</key><dict><key>IOProviderClass</key><string>IOPCIDevice</string><key>IONameMatch</key><string>pci8086,a1*</string></dict>");
    assert!(match_pci(0, &p, &d).is_some());
    // a GPU without an ACPI node is named "display"; with one, it takes the node's name
    let mut g = pci(0x10de, 0x1382, 0x030000);
    let display = one("<key>D</key><dict><key>IOProviderClass</key><string>IOPCIDevice</string><key>IONameMatch</key><string>display</string></dict>");
    assert!(match_pci(0, &display, &g).is_some());
    g.acpi_path = Some("\\_SB_.PCI0.PEG0.GFX0".into());
    assert!(match_pci(0, &display, &g).is_none());
    let gfx0 = one("<key>G</key><dict><key>IOProviderClass</key><string>IOPCIDevice</string><key>IONameMatch</key><string>GFX0</string></dict>");
    assert!(match_pci(0, &gfx0, &g).is_some());
    // ACPI padding goes: XHC_ is XHC
    let mut x = pci(0x8086, 0xa12f, 0x0c0330);
    x.acpi_path = Some("\\_SB_.PCI0.XHC_".into());
    assert_eq!(x.acpi_name().as_deref(), Some("XHC"));
}

#[test]
fn unchecked_keys_make_a_maybe() {
    let d = pci(0x8086, 0x1912, 0x030000);
    let p = one(
        "<key>P</key><dict><key>IOProviderClass</key><string>IOPCIDevice</string><key>IOPCIMatch</key><string>0x19128086</string>\
         <key>IOPropertyMatch</key><dict><key>built-in</key><true/></dict><key>IOResourceMatch</key><string>IOBSD</string></dict>",
    );
    let h = match_pci(0, &p, &d).unwrap();
    assert_eq!(h.certainty, Certainty::Maybe);
    assert_eq!(h.needs.len(), 1, "IOBSD is published on every boot: {:?}", h.needs);
    assert!(h.needs[0].starts_with("IOPropertyMatch"));
}

#[test]
fn winners_per_category_by_score() {
    let c = catalog(&[
        (
            "com.apple.iokit.IONDRVSupport",
            "<key>1</key><dict><key>IOProviderClass</key><string>IOPCIDevice</string><key>IOClass</key><string>IONDRVFramebuffer</string>\
             <key>IOMatchCategory</key><string>IOFramebuffer</string><key>IOPCIClassMatch</key><string>0x03000000&amp;0xff000000</string>\
             <key>IOProbeScore</key><integer>0</integer></dict>",
        ),
        (
            "net.summyt.anathema.fb",
            "<key>FB</key><dict><key>IOProviderClass</key><string>IOPCIDevice</string><key>IOClass</key><string>AnathemaFB</string>\
             <key>IOMatchCategory</key><string>IOFramebuffer</string><key>IOPCIClassMatch</key><string>0x03000000&amp;0xff000000</string>\
             <key>IOProbeScore</key><integer>60000</integer></dict>",
        ),
        (
            "net.summyt.anathema.usbmap",
            "<key>M</key><dict><key>IOProviderClass</key><string>IOPCIDevice</string><key>IOClass</key><string>AnathemaUSBMap</string>\
             <key>IOPCIClassMatch</key><string>0x0c033000</string><key>IOProbeScore</key><integer>100000</integer></dict>",
        ),
        (
            "com.apple.driver.usb.AppleUSBXHCIPCI",
            "<key>X</key><dict><key>IOProviderClass</key><string>IOPCIDevice</string><key>IOClass</key><string>AppleUSBXHCIPCI</string>\
             <key>IOPCIClassMatch</key><string>0x0c033000</string></dict>\
             <key>N</key><dict><key>IOProviderClass</key><string>IOPCIDevice</string><key>IOClass</key><string>Negative</string>\
             <key>IOPCIClassMatch</key><string>0x0c033000</string><key>IOProbeScore</key><integer>18446744073709541616</integer></dict>",
        ),
    ]);
    assert_eq!(c.personalities.iter().find(|p| p.class == "Negative").unwrap().score, -10000);
    assert!(c.personalities.iter().find(|p| p.class == "AnathemaFB").unwrap().anathema);
    let ps = &c.personalities;
    let gpu = pci(0x8086, 0x1912, 0x030000);
    let hits: Vec<Hit> = ps.iter().enumerate().filter_map(|(i, p)| match_pci(i, p, &gpu)).collect();
    let w = winners(&hits, ps);
    assert_eq!(w.len(), 1);
    assert_eq!(ps[w[0].index].class, "AnathemaFB");
    // the USB map kext only probes: Apple's xHCI driver is the one that attaches, the negative score is behind it
    let xhci = pci(0x8086, 0xa12f, 0x0c0330);
    let hits: Vec<Hit> = ps.iter().enumerate().filter_map(|(i, p)| match_pci(i, p, &xhci)).collect();
    assert_eq!(hits.len(), 3);
    let w = winners(&hits, ps);
    assert_eq!(w.iter().map(|h| ps[h.index].class.as_str()).collect::<Vec<_>>(), ["AppleUSBXHCIPCI"]);
}

#[test]
fn x86_64_personalities_replace_the_plain_ones() {
    let text = "<?xml version=\"1.0\"?><plist version=\"1.0\"><dict><key>CFBundleIdentifier</key><string>com.example.n</string>\
        <key>IOKitPersonalities</key><dict><key>arm</key><dict><key>IOProviderClass</key><string>AppleARMIODevice</string></dict></dict>\
        <key>IOKitPersonalities_x86_64</key><dict><key>x86</key><dict><key>IOProviderClass</key><string>IOPCIDevice</string></dict></dict>\
        </dict></plist>";
    let mut c = Catalog::default();
    c.add_info(&plist::parse(text).unwrap());
    assert_eq!(c.personalities.len(), 1);
    assert_eq!(c.personalities[0].name, "x86");
}

#[test]
fn reads_the_prelink_info_of_an_xkc() {
    let plist = b"<?xml version=\"1.0\"?><plist version=\"1.0\"><dict><key>_PrelinkInfoDictionary</key><array>\
        <dict><key>CFBundleIdentifier</key><string>com.example.a</string></dict>\
        <dict><key>CFBundleIdentifier</key><string>net.summyt.anathema.b</string></dict></array></dict></plist>\0";
    let mut x = Vec::new();
    let plist_off = 0x4000u64;
    for v in [anathema_kc::link::MAGIC, 0xffff_ff80_0200_0000, 0, plist_off, plist.len() as u64, 0, 0, 0] {
        x.extend_from_slice(&v.to_le_bytes());
    }
    x.resize(64 + plist_off as usize, 0);
    x.extend_from_slice(plist);
    let p = catalog::xkc_plist(&x).unwrap();
    let c = catalog::from_prelink_plist(p, "x").unwrap();
    assert_eq!(c.kexts, ["com.example.a", "net.summyt.anathema.b"]);
    x[0] ^= 1;
    assert!(catalog::xkc_plist(&x).is_err());
}

#[test]
fn virtio_types() {
    let mut d = pci(0x1af4, 0x1000, 0x020000);
    assert_eq!(virtio_primary(&d), Some(0x0001_1af4));
    d.subsystem = Some((0x1af4, 0x0001));
    assert_eq!(virtio_primary(&d), Some(0x0001_1af4));
    // modern ids: 0x1040 + type (sound is 25)
    let s = pci(0x1af4, 0x1059, 0x040100);
    assert_eq!(virtio_primary(&s), Some(0x0019_1af4));
    let apple = pci(0x106b, 0x1a00, 0x018000);
    assert_eq!(virtio_primary(&apple), Some(0x1a00_106b));
    let p = one("<key>V</key><dict><key>IOProviderClass</key><string>AppleVirtIOTransport</string><key>IOVirtIOPrimaryMatch</key><string>0x00191af4</string></dict>");
    assert!(match_virtio(0, &p, 0x0019_1af4).is_some());
    assert!(match_virtio(0, &p, 0x0001_1af4).is_none());
}

fn usb_dev() -> UsbDev {
    UsbDev {
        id: "1-4".into(),
        vendor: 0x0b95,
        product: 0x1790,
        bcd_device: Some(0x0200),
        speed: Some("5000".into()),
        interfaces: vec![UsbInterface { number: 0, class: 0xff, subclass: 0xff, protocol: 0, ..Default::default() }],
        ..Default::default()
    }
}

#[test]
fn usb_matching_rules() {
    let d = usb_dev();
    let iface = d.interfaces[0].clone();
    let dev_ids = one(
        "<key>D</key><dict><key>IOProviderClass</key><string>IOUSBHostDevice</string>\
         <key>idVendor</key><integer>2965</integer><key>idProduct</key><integer>6032</integer></dict>",
    );
    assert!(match_usb(0, &dev_ids, &d, None).is_some());
    // device personalities never match an interface and the other way round
    assert!(match_usb(0, &dev_ids, &d, Some(&iface)).is_none());
    let if_ids = one(
        "<key>I</key><dict><key>IOProviderClass</key><string>IOUSBHostInterface</string><key>idVendor</key><integer>2965</integer>\
         <key>idProduct</key><integer>6032</integer><key>bConfigurationValue</key><integer>1</integer><key>bInterfaceNumber</key><integer>0</integer></dict>",
    );
    let h = match_usb(0, &if_ids, &d, Some(&iface)).unwrap();
    assert!(h.specificity > match_usb(0, &dev_ids, &d, None).unwrap().specificity - 1);
    assert!(match_usb(0, &if_ids, &d, None).is_none());
    // "*" matches anything, idProductMask masks
    let star = one("<key>S</key><dict><key>IOProviderClass</key><string>IOUSBHostDevice</string><key>idVendor</key><integer>2965</integer><key>idProduct</key><string>*</string></dict>");
    assert!(match_usb(0, &star, &d, None).is_some());
    let masked = one(
        "<key>M</key><dict><key>IOProviderClass</key><string>IOUSBHostDevice</string><key>idVendor</key><integer>2965</integer>\
         <key>idProduct</key><integer>6033</integer><key>idProductMask</key><integer>65520</integer></dict>",
    );
    assert!(match_usb(0, &masked, &d, None).is_some());
    let array = one(
        "<key>A</key><dict><key>IOProviderClass</key><string>IOUSBHostDevice</string><key>idVendor</key><integer>2965</integer>\
         <key>idProductArray</key><array><integer>1</integer><integer>6032</integer></array></dict>",
    );
    assert!(match_usb(0, &array, &d, None).is_some());
    // a class match on a vendor-specific interface needs the vendor
    let vendor_class = one("<key>V</key><dict><key>IOProviderClass</key><string>IOUSBHostInterface</string><key>bInterfaceClass</key><integer>255</integer></dict>");
    assert!(match_usb(0, &vendor_class, &d, Some(&iface)).is_none());
    // USBSpeed: 5 Gb/s is Apple's 4
    let ss_hub = one("<key>H</key><dict><key>IOProviderClass</key><string>IOUSBHostDevice</string><key>bDeviceClass</key><integer>0</integer><key>USBSpeed</key><integer>4</integer></dict>");
    assert!(match_usb(0, &ss_hub, &d, None).is_some());
    let mut slow = d.clone();
    slow.speed = Some("480".into());
    assert!(match_usb(0, &ss_hub, &slow, None).is_none());
    // without a speed in the input (the loader's dump) it is a maybe
    slow.speed = None;
    assert_eq!(match_usb(0, &ss_hub, &slow, None).unwrap().certainty, Certainty::Maybe);
}

#[test]
fn acpi_hid_and_cid() {
    let a = AcpiDev { id: "PNP0A08:00".into(), hid: "PNP0A08".into(), cids: vec!["PNP0A03".into()], path: Some("\\_SB_.PCI0".into()) };
    let p = one("<key>R</key><dict><key>IOProviderClass</key><string>IOACPIPlatformDevice</string><key>IONameMatch</key><string>PNP0A03</string></dict>");
    assert_eq!(match_acpi(0, &p, &a).unwrap().via, "IONameMatch PNP0A03");
    let p = one("<key>E</key><dict><key>IOProviderClass</key><string>IOACPIPlatformDevice</string><key>IONameMatch</key><string>PNP0C09</string></dict>");
    assert!(match_acpi(0, &p, &a).is_none());
}

#[test]
fn parses_lspci_text() {
    let nn = "00:02.0 VGA compatible controller [0300]: Intel Corporation HD Graphics 530 [8086:1912] (rev 06)\n\
              00:14.0 USB controller [0c03]: Intel Corporation 100 Series/C230 Series Chipset Family USB 3.0 xHCI Controller [8086:a12f] (rev 31)\n\
              03:00.0 Ethernet controller [0200]: Qualcomm Atheros Killer E2400 Gigabit Ethernet Controller [1969:e0a1] (rev 10)\n\
              0000:04:00.0 Non-Volatile memory controller [0108]: Samsung Electronics Co Ltd NVMe SSD Controller [144d:a80a]\n";
    let inv = inventory::parse(nn).unwrap();
    assert_eq!(inv.pci.len(), 4);
    assert_eq!((inv.pci[0].vendor, inv.pci[0].device, inv.pci[0].revision), (0x8086, 0x1912, 0x06));
    assert_eq!(inv.pci[0].class, 0x030000);
    // the programming interface guessed from "xHCI" in the name
    assert_eq!(inv.pci[1].class, 0x0c0330);
    assert!(inv.pci[1].prog_if_known);
    assert_eq!(inv.pci[3].bdf, "0000:04:00.0");
    assert_eq!(inv.pci[3].class, 0x010802);
    assert_eq!(inv.pci[2].subsystem, None);
    let nnvk = "00:14.0 USB controller [0c03]: Intel Corporation Device [8086:a12f] (rev 31) (prog-if 30 [XHCI])\n\
                \tSubsystem: Dell Device [1028:06b9]\n\tFlags: bus master, medium devsel, latency 0, IRQ 125\n\
                \tKernel driver in use: xhci_hcd\n\n\
                00:1f.3 Audio device [0403]: Intel Corporation 100 Series/C230 Series Chipset Family HD Audio Controller [8086:a170] (rev 31)\n";
    let inv = inventory::parse(nnvk).unwrap();
    assert_eq!(inv.pci[0].class, 0x0c0330);
    assert_eq!(inv.pci[0].subsystem, Some((0x1028, 0x06b9)));
    assert_eq!(inv.pci[0].linux_driver.as_deref(), Some("xhci_hcd"));
    assert!(!inv.pci[1].prog_if_known || inv.pci[1].class == 0x040300);
    assert!(inventory::parse("hello\n").is_err());
}

#[test]
fn parses_the_probe_format() {
    let text = "# anathema hwprobe 1\n# note: hello\n\n[system]\nsource=linux\ncpu=Intel(R) Core(TM) i7-6700\n\
        [pci 0000:00:1f.3]\nvendor=8086\ndevice=a170\nsubsystem_vendor=1028\nsubsystem_device=06b9\nclass=040300\nrevision=31\nacpi_path=\\_SB_.PCI0.HDAS\n\
        [usb 1-4]\ncontroller=0000:00:14.0\nvendor=046d\nproduct=c52b\nclass=00\nsubclass=00\nprotocol=00\nspeed=12\ninterfaces=0:03/01/01 1:03/01/02\ndrivers=0:usbhid\n\
        [hda hwC0D0]\ncontroller=0000:00:1f.3\nvendor_id=10ec0867\n\
        [acpi DSDT]\nsignature=DSDT\noem_id=DELL\noem_table_id=CBX3\n\
        [acpidev PNP0A08:00]\nhid=PNP0A08\ncids=PNP0A03\n\
        [raw lspci -nn]\n| 00:1f.3 Audio device [0403]: Intel Corporation HD Audio [8086:a170] (rev 31)\n";
    let inv = inventory::parse(text).unwrap();
    assert_eq!(inv.source, "linux");
    assert_eq!(inv.system("cpu"), Some("Intel(R) Core(TM) i7-6700"));
    assert_eq!(inv.notes, ["hello"]);
    assert_eq!(inv.pci[0].reg2c(), Some(0x06b9_1028));
    assert_eq!(inv.pci[0].lspci_name.as_deref(), Some("Intel Corporation HD Audio"));
    assert_eq!(inv.usb[0].interfaces.len(), 2);
    assert_eq!(inv.usb[0].interfaces[0].linux_driver.as_deref(), Some("usbhid"));
    assert_eq!(inv.hda[0].vendor_id, 0x10ec_0867);
    assert_eq!(inv.acpi_tables[0].oem_table_id, "CBX3");
    assert_eq!(inv.acpi_devices[0].cids, ["PNP0A03"]);
}

#[test]
fn report_marks_missing_and_ours() {
    let c = catalog(&[
        (
            "net.summyt.anathema.fb",
            "<key>FB</key><dict><key>IOProviderClass</key><string>IOPCIDevice</string><key>IOClass</key><string>AnathemaFB</string>\
             <key>IOMatchCategory</key><string>IOFramebuffer</string><key>IOPCIClassMatch</key><string>0x03000000&amp;0xff000000</string>\
             <key>IOProbeScore</key><integer>60000</integer></dict>",
        ),
    ]);
    let extra = catalog(&[(
        "net.summyt.anathema.alc",
        "<key>ALC</key><dict><key>IOProviderClass</key><string>IOPCIDevice</string><key>IOClass</key><string>AnathemaALC</string>\
         <key>IOPCIMatch</key><string>0xe0a11969</string></dict>",
    )]);
    let inv = inventory::parse(
        "# anathema hwprobe 1\n[pci 0000:00:02.0]\nvendor=8086\ndevice=1912\nclass=030000\n\
         [pci 0000:03:00.0]\nvendor=1969\ndevice=e0a1\nclass=020000\n[pci 0000:00:16.0]\nvendor=8086\ndevice=a13a\nclass=078000\n",
    )
    .unwrap();
    let o = report::Options { image: &c, extra: Some(&extra), pci_ids: None, usb_ids: None };
    let a = report::analyze(&inv, &o);
    assert_eq!(a.pci[0].status, Status::Driver);
    assert!(a.pci[0].ours);
    assert_eq!(a.pci[1].status, Status::Missing);
    assert!(a.pci[1].notes.iter().any(|n| n.contains("AnathemaALC")), "{:?}", a.pci[1].notes);
    assert_eq!(a.pci[2].status, Status::NotNeeded);
    let md = report::render(&inv, &o, &a);
    assert!(md.contains("**MISSING**"));
    assert!(md.contains("accelerator: none (software rendering)"));
}

#[test]
fn the_dell_fixture_parses() {
    let text = include_str!("../../../tools/hwprobe/fixtures/dell-xps8900-guess.txt");
    let inv = inventory::parse(text).unwrap();
    assert!(inv.notes.iter().any(|n| n.starts_with("GUESS")));
    assert!(inv.pci.iter().any(|p| p.vendor == 0x8086 && p.device == 0x1912));
    assert_eq!(inv.acpi_tables.iter().find(|t| t.signature == "DSDT").unwrap().oem_table_id, "CBX3");
}
