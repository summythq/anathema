//! What the installer writes for the start menu, by its own efi.rs and bootmove.rs. Only these two files are built, so
//! this takes seconds and their tests run here too (`cargo test`).
//!   fwsim-write system|stale DIR ...           as fwsim-install (run.py uses it for the PC before we come)
//!   fwsim-write other|macos DIR PLACE SPEC     the boot entries, with that system first; prints what start.cfg gets
//! PLACE is NUMBER FIRST SECTORS GUIDHEX; SPEC is the other system: LABEL PATH and its PLACE.
#![allow(dead_code)]
#[path = "../../../gui/installer/src/bootmove.rs"]
mod bootmove;
#[path = "../../../gui/installer/src/bootplan.rs"]
mod bootplan;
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
            let (p, o) = (place(3), place(9));
            let esp = bootmove::Esp { number: p.0, first_lba: p.1, sectors: p.2, unique: p.3 };
            let other = efi::Loader { label: a[7].clone(), partition: o.0, first_lba: o.1, sectors: o.2, unique: o.3, path: a[8].clone(), mbr: false };
            eprintln!("{:?}", efi::arrange(vars, &esp.option(efi::OWN_PATH), esp.unique, &other, a[1] == "macos"));
            print!("{}", bootmove::settings(&other, &format!("{} on a test drive", a[7]), a[1] == "macos"));
        }
        d => panic!("no {d}"),
    }
}
