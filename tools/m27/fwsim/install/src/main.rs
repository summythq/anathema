//! Writes boot variables into a folder shaped like efivarfs, with the installer's own efi.rs.
//!   fwsim-install system DIR LABEL PATH NUMBER FIRST SECTORS GUIDHEX   another system's installer: its entry, put first
//!   fwsim-install start-other|start-macos DIR LABEL PATH NUMBER FIRST SECTORS GUIDHEX NUMBER FIRST SECTORS GUIDHEX
//!                                                                       the start menu: the other system, then ours
//!   fwsim-install DESIGN DIR NUMBER FIRST SECTORS GUIDHEX              ours, as DESIGN does it (the match below)
use anathema_installer::efi;
use std::fs;
use std::path::Path;

/// Where our loader is when it is not at the fallback path. run.py puts the file there.
const OWN_PATH: &str = "\\EFI\\Anathema\\BOOTX64.EFI";

fn guid(hex: &str) -> [u8; 16] {
    let b: Vec<u8> = (0..32).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()).collect();
    b.try_into().unwrap()
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let vars = Path::new(&a[2]);
    let place = &a[a.len() - 4..];
    let id = guid(&place[3]);
    let option = |label: &str, path: &str| efi::load_option(label, place[0].parse().unwrap(), place[1].parse().unwrap(), place[2].parse().unwrap(), id, path);
    let (order, next) = (vars.join(efi::order_file()), vars.join(efi::next_file()));
    match a[1].as_str() {
        "system" => {
            let names: Vec<String> = fs::read_dir(vars).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
            let number = efi::free_number(&names).unwrap();
            fs::write(vars.join(efi::entry_file(number)), efi::variable(&option(&a[3], &a[4]))).unwrap();
            let mut o = vec![number];
            o.extend(fs::read(&order).map(|f| efi::parse_order(&f)).unwrap_or_default());
            fs::write(&order, efi::variable(&o.iter().flat_map(|n| n.to_le_bytes()).collect::<Vec<u8>>())).unwrap();
        }
        // a PC with a number in its order whose entry is gone: at a[3] = first, middle, last or two-*. The number is the one
        // that efi.rs takes next. For "middle" there is also an entry for a drive that was taken out.
        "stale" => {
            let names: Vec<String> = fs::read_dir(vars).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
            let number = efi::free_number(&names).unwrap();
            let mut o = efi::parse_order(&fs::read(&order).unwrap());
            let at = match a[3].as_str() {
                "first" => 0,
                "middle" => {
                    fs::write(vars.join(efi::entry_file(number + 1)), efi::variable(&efi::load_option("Old drive", 1, 2048, 2048, [0x33; 16], "\\EFI\\old\\old.efi"))).unwrap();
                    o.push(number + 1);
                    1
                }
                "last" => o.len(),
                // two systems that were deleted: the lower number first and the higher last, the other way round, or
                // both ahead as their installers left them
                "two-low" => {
                    o.push(number + 1);
                    0
                }
                "two-high" => {
                    o.insert(0, number + 1);
                    o.len()
                }
                "two-front" => {
                    o.insert(0, number + 1);
                    1
                }
                p => panic!("stale {p}"),
            };
            o.insert(at, number);
            fs::write(&order, efi::variable(&o.iter().flat_map(|n| n.to_le_bytes()).collect::<Vec<u8>>())).unwrap();
        }
        // the same call as target.rs makes at the end of an installation
        "beta1" => println!("{:?}", efi::add_entry(vars, &option(efi::LABEL, efi::LOADER_PATH), id)),
        // beta1's places without the start of ours at the first restart
        "menu" | "no-next" => {
            println!("{:?}", efi::add_entry(vars, &option(efi::LABEL, efi::LOADER_PATH), id));
            let _ = fs::remove_file(&next);
        }
        "named-last" => {
            println!("{:?}", efi::add_entry(vars, &option(efi::LABEL, OWN_PATH), id));
            let _ = fs::remove_file(&next);
        }
        "unlisted" => {
            let before = fs::read(&order).ok();
            println!("{:?}", efi::add_entry(vars, &option(efi::LABEL, OWN_PATH), id));
            let _ = fs::remove_file(&next);
            match before {
                Some(b) => fs::write(&order, b).unwrap(),
                None => drop(fs::remove_file(&order)),
            }
        }
        #[cfg(feature = "arrange")]
        d @ ("start-other" | "start-macos") => {
            let n = |i: usize| a[i].parse::<u64>().unwrap();
            let other = efi::Loader { label: a[3].clone(), partition: n(5) as u32, first_lba: n(6), sectors: n(7), unique: guid(&a[8]), path: a[4].clone(), mbr: false };
            println!("{:?}", efi::arrange(vars, &option(efi::LABEL, efi::OWN_PATH), id, &other, d == "start-macos"));
        }
        // no entry, with and without a fallback file
        "file-only" | "nothing" => println!("no entry"),
        d => panic!("no design {d}"),
    }
}
