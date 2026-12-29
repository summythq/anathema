//! What the installer writes for the start menu, by its own efi.rs and bootmove.rs. Only these two files are built, so
//! this takes seconds and their tests run here too (`cargo test`).
//!   fwsim-write system|stale DIR ...           as fwsim-install (run.py uses it for the PC before we come)
//!   fwsim-write other|macos DIR PLACE SPEC     the boot entries, with that system first; prints what start.cfg gets
//!   fwsim-write unlist|switch-off DIR NUMBER   takes an entry out of the boot order, or clears its ACTIVE flag
//!   With several SPECs, in the order of the drives, `other` and `macos` choose between them as the installer does.
//!   FWSIM_BEHIND says for each what its BCD would (there, gone, unknown); where the installer asks, FWSIM_PICK is the
//!   answer, and asking without one, or not asking with one, is a failure.
//! PLACE is NUMBER FIRST SECTORS GUIDHEX; SPEC is the other system: LABEL PATH and its PLACE.
#![allow(dead_code)]
#[path = "../../../gui/installer/src/bcd.rs"]
mod bcd;
#[path = "../../../gui/installer/src/bootmove.rs"]
mod bootmove;
#[path = "../../../gui/installer/src/efi.rs"]
mod efi;
mod gpt {
    pub const SECTOR: u64 = 512;
}
mod model {
    #[derive(Clone, Debug, PartialEq, Eq)]
    pub enum BootEntry {
        Listed { number: u16 },
        OnceOnly { number: u16, why: String },
        None { why: String },
    }
    pub fn is_macos_of_ours(other: &str) -> bool {
        other.starts_with("Earlier macOS") || other.starts_with("Other macOS")
    }
}
use std::fs;
use std::path::Path;

fn guid(hex: &str) -> [u8; 16] {
    (0..32).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()).collect::<Vec<u8>>().try_into().unwrap()
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let vars = Path::new(&a[2]);
    let place = |at: usize| (a[at].parse::<u32>().unwrap(), a[at + 1].parse::<u64>().unwrap(), a[at + 2].parse::<u64>().unwrap(), guid(&a[at + 3]));
    let put_order = |o: &[u16]| fs::write(vars.join(efi::order_file()), efi::variable(&o.iter().flat_map(|n| n.to_le_bytes()).collect::<Vec<u8>>())).unwrap();
    let names = || -> Vec<String> { fs::read_dir(vars).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect() };
    let order = fs::read(vars.join(efi::order_file())).map(|f| efi::parse_order(&f)).unwrap_or_default();
    let number = efi::free_number(&names()).unwrap();
    match a[1].as_str() {
        "system" => {
            let p = place(5);
            fs::write(vars.join(efi::entry_file(number)), efi::variable(&efi::load_option(&a[3], p.0, p.1, p.2, p.3, &a[4]))).unwrap();
            put_order(&[vec![number], order].concat());
        }
        "stale" => put_order(&[vec![number], order].concat()),
        "other" | "macos" => {
            let p = place(3);
            let found: Vec<efi::Loader> = (7..a.len()).step_by(6).map(|i| (i, place(i + 2))).map(|(i, o)| efi::Loader { label: a[i].clone(), partition: o.0, first_lba: o.1, sectors: o.2, unique: o.3, path: a[i + 1].clone(), mbr: false }).collect();
            let esp = bootmove::Esp { number: p.0, first_lba: p.1, sectors: p.2, unique: p.3, label: efi::LABEL };
            let behind: Vec<bcd::Behind> = std::env::var("FWSIM_BEHIND").unwrap_or_default().split(',').map(|w| match w { "there" => bcd::Behind::There, "gone" => bcd::Behind::Gone, _ => bcd::Behind::Unknown }).chain(std::iter::repeat(bcd::Behind::Unknown)).take(found.len()).collect();
            let (seen, first) = efi::seen(vars, &found, &vec![efi::WINDOWS; found.len()], &behind);
            let pick: Option<usize> = std::env::var("FWSIM_PICK").ok().and_then(|p| p.parse().ok());
            let other = match (efi::the_one(&seen, first, usize::MAX), pick) {
                (Ok(one), None) => found[one].clone(),
                (Err(which), Some(p)) if which.contains(&p) => found[p].clone(),
                (got, pick) => panic!("the installer would say {got:?}, the case answers {pick:?}"),
            };
            eprintln!("{:?}", efi::arrange(vars, &esp.option(efi::OWN_PATH), esp.unique, &other, a[1] == "macos"));
            print!("{}", bootmove::settings(&other, &format!("{} on a test drive", a[7]), a[1] == "macos"));
        }
        // an entry for a program inside the firmware, as every PC has one
        "setup" => {
            let mut v = efi::load_option("Setup", 1, 1, 1, [0; 16], "x");
            v.truncate(6 + 12);
            v.extend([4, 6, 20, 0].iter().chain(&[0x77; 16]).chain(&[0x7f, 0xff, 4, 0]));
            v[4..6].copy_from_slice(&24u16.to_le_bytes());
            fs::write(vars.join(efi::entry_file(number)), efi::variable(&v)).unwrap();
            put_order(&[order, vec![number]].concat());
        }
        "unlist" => {
            let gone: u16 = a[3].parse().unwrap();
            put_order(&order.into_iter().filter(|n| *n != gone).collect::<Vec<_>>());
        }
        "switch-off" => {
            let at = vars.join(efi::entry_file(a[3].parse().unwrap()));
            let mut v = fs::read(&at).unwrap();
            v[4] &= !1;
            fs::write(&at, v).unwrap();
        }
        d => panic!("no {d}"),
    }
}
