//! anathema-drvcov: which driver in a boot image matches each device of a PC (docs/driver-coverage.md).
//!
//! usage: anathema-drvcov INVENTORY (--kc xkc.bin | --kexts DIR [--kexts DIR ...]) [--also DIR|xkc.bin ...]
//!                        [--pci-ids FILE] [--usb-ids FILE] [--no-ids] [-o REPORT.md]

use anathema_kc::drvcov::{catalog, ids::IdNames, inventory, report};
use anyhow::{bail, Context, Result};
use std::path::PathBuf;

const USAGE: &str = "usage: anathema-drvcov INVENTORY (--kc xkc.bin | --kexts DIR [--kexts DIR ...]) [--also DIR|xkc.bin ...]
                       [--pci-ids FILE] [--usb-ids FILE] [--no-ids] [-o REPORT.md]

  INVENTORY      hwprobe.txt (tools/hwprobe), \\anathema\\hwdump.txt (the loader), or lspci -nn / -nnvk output
  --kc FILE      the boot image: an xkc.bin (its prelink info lists the kexts)
  --kexts DIR    the boot image as kext folders (*.kext bundles, or source folders with an Info.plist); repeatable
  --also X       kexts not in the image (a KDK's Extensions, tools/m27/kext): named for devices with no driver
  --pci-ids F    device names from this pci.ids (default: a system copy, if there is one; never downloaded)
  --usb-ids F    the same for usb.ids
  --no-ids       no pci.ids / usb.ids names
  -o FILE        write the Markdown report there instead of stdout";

fn load(p: &PathBuf) -> Result<catalog::Catalog> {
    if p.is_dir() {
        catalog::from_dirs(std::slice::from_ref(p))
    } else {
        catalog::from_xkc(p)
    }
}

fn main() -> Result<()> {
    let mut inv_path = None;
    let (mut kc, mut kexts, mut also) = (None, Vec::new(), Vec::new());
    let (mut pci_ids, mut usb_ids, mut no_ids, mut out) = (None, None, false, None);
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        let mut val = |what: &str| args.next().with_context(|| format!("{what} needs a value"));
        match a.as_str() {
            "--kc" => kc = Some(PathBuf::from(val("--kc")?)),
            "--kexts" => kexts.push(PathBuf::from(val("--kexts")?)),
            "--also" => also.push(PathBuf::from(val("--also")?)),
            "--pci-ids" => pci_ids = Some(PathBuf::from(val("--pci-ids")?)),
            "--usb-ids" => usb_ids = Some(PathBuf::from(val("--usb-ids")?)),
            "--no-ids" => no_ids = true,
            "-o" | "--out" => out = Some(PathBuf::from(val("-o")?)),
            "-h" | "--help" => {
                println!("{USAGE}");
                return Ok(());
            }
            s if s.starts_with('-') => bail!("unknown option {s}\n{USAGE}"),
            _ if inv_path.is_none() => inv_path = Some(PathBuf::from(a)),
            _ => bail!("one inventory at a time\n{USAGE}"),
        }
    }
    let Some(inv_path) = inv_path else { bail!("no inventory file\n{USAGE}") };
    let bytes = std::fs::read(&inv_path).with_context(|| format!("reading {}", inv_path.display()))?;
    let inv = inventory::parse(&String::from_utf8_lossy(&bytes))?;
    let image = match (kc, kexts.is_empty()) {
        (Some(k), true) => catalog::from_xkc(&k)?,
        (None, false) => catalog::from_dirs(&kexts)?,
        (Some(_), false) => bail!("--kc or --kexts, not both"),
        (None, true) => bail!("no boot image: give --kc xkc.bin or --kexts DIR\n{USAGE}"),
    };
    let extra = if also.is_empty() {
        None
    } else {
        let mut e = catalog::Catalog::default();
        let mut labels = Vec::new();
        for a in &also {
            let c = load(a)?;
            labels.push(c.label.clone());
            e.kexts.extend(c.kexts.iter().filter(|k| !e.kexts.contains(k)).cloned().collect::<Vec<_>>());
            e.personalities.extend(c.personalities);
        }
        e.label = labels.join(" + ");
        Some(e)
    };
    let pci = if no_ids { None } else { IdNames::find(pci_ids.as_deref(), "pci.ids") };
    let usb = if no_ids { None } else { IdNames::find(usb_ids.as_deref(), "usb.ids") };
    let o = report::Options { image: &image, extra: extra.as_ref(), pci_ids: pci.as_ref().map(|p| &p.0), usb_ids: usb.as_ref().map(|p| &p.0) };
    let a = report::analyze(&inv, &o);
    let text = report::render(&inv, &o, &a);
    match out {
        Some(p) => std::fs::write(&p, text).with_context(|| format!("writing {}", p.display()))?,
        None => print!("{text}"),
    }
    Ok(())
}
