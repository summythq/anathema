//! Read-only bridge for both hosts. Input is a snapshot, never a device path.
//! Only an active, named GPT entry on this ESP can be the other system.
//! The host verifies its file and reserves a free number before applying the plan.
#[allow(dead_code)]
#[path = "../gui/installer/src/bootplan.rs"]
mod bootplan;
use bootplan::*;
use std::collections::BTreeMap;
use std::io::{self, BufRead};

fn bytes(s: &str) -> Result<Vec<u8>, &'static str> {
    if !s.is_ascii() || s.len() % 2 != 0 {
        return Err("invalid firmware snapshot");
    }
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).map_err(|_| "invalid hex"))
        .collect()
}

fn hex(v: &[u8]) -> String {
    v.iter().map(|b| format!("{b:02x}")).collect()
}

fn other_path(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    lower.starts_with("\\efi\\")
        && lower.ends_with(".efi")
        && !lower.starts_with("\\efi\\boot\\")
        && !lower.starts_with("\\efi\\anathema\\")
        && path.len() < 512
        && path[1..].split('\\').all(|p| {
            !p.is_empty()
                && !p.ends_with(['.', ' '])
                && p.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b" ._-+".contains(&b))
        })
}

fn run() -> Result<(), &'static str> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let [id, first, free, previous, extent] = &args[..] else {
        return Err("expected ESP, first, free number, previous path and checked ESP geometry");
    };
    let guid: [u8; 16] = bytes(id)?.try_into().map_err(|_| "invalid ESP")?;
    let macos = match first.as_str() {
        "other" => false,
        "macos" => true,
        _ => return Err("choose other or macos"),
    };
    let mut vars = BTreeMap::new();
    for line in io::stdin().lock().lines() {
        let line = line.map_err(|_| "cannot read snapshot")?;
        let (key, value) = line.split_once(' ').ok_or("invalid snapshot")?;
        vars.insert(key.to_owned(), bytes(value)?);
    }
    let raw = vars.get("BootOrder").ok_or("missing BootOrder")?;
    let order = parse_order(raw);
    if raw.len() % 2 != 0
        || order.is_empty()
        || order
            .iter()
            .enumerate()
            .any(|(i, n)| order[..i].contains(n))
    {
        return Err("invalid or empty BootOrder");
    }
    let mut ours = None;
    let mut other = None;
    for (key, value) in &vars {
        let Ok(number) = u16::from_str_radix(key.get(4..).unwrap_or(""), 16) else {
            continue;
        };
        let Some(option) = value.get(4..) else {
            continue;
        };
        let Some((label, nodes)) = parse_option(option) else {
            continue;
        };
        if partition_of(&nodes) != Some(guid) {
            continue;
        }
        let Some(file) = file_path(&nodes) else {
            continue;
        };
        let path = format!("\\{}", file.trim_start_matches('\\'));
        let Some(hd) = nodes
            .iter()
            .find(|n| n.0 == 4 && n.1 == 1 && n.2.len() == 38)
            .map(|n| &n.2)
        else {
            continue;
        };
        if hd[36..] != [2, 2] || nodes.iter().filter(|n| n.0 == 4).count() != 2 {
            continue;
        }
        let loader = Loader {
            partition: u32::from_le_bytes(hd[..4].try_into().unwrap()),
            first_lba: u64::from_le_bytes(hd[4..12].try_into().unwrap()),
            sectors: u64::from_le_bytes(hd[12..20].try_into().unwrap()),
            unique: guid,
            mbr: false,
            path,
            label,
        };
        if format!(
            "{}:{}:{}",
            loader.partition, loader.first_lba, loader.sectors
        ) != *extent
        {
            return Err("UEFI partition number, start or size does not match the checked ESP");
        }
        if loader.path.eq_ignore_ascii_case(OWN_PATH) {
            if loader.label != LABEL || ours.replace(number).is_some() {
                return Err("ambiguous Anathema entry");
            }
            continue;
        }
        if option[0] & 1 == 0
            || !other_path(&loader.path)
            || (previous != "-" && !previous.eq_ignore_ascii_case(&loader.path))
        {
            continue;
        }
        if let Some(i) = order.iter().position(|n| *n == number) {
            if other.as_ref().is_none_or(|(rank, _)| i < *rank) {
                other = Some((i, loader));
            }
        }
    }
    let (rank, loader) =
        other.ok_or("no active named UEFI loader for the other system on this ESP")?;
    let n = match ours {
        Some(n) => n,
        None => {
            let n = free.parse().map_err(|_| "no free boot entry")?;
            if order.contains(&n) || vars.contains_key(&format!("Boot{n:04X}")) {
                return Err("boot number in use");
            }
            n
        }
    };
    if vars
        .get("BootNext")
        .is_some_and(|v| v.len() != 6 || parse_order(v).contains(&n))
    {
        return Err("invalid or pending one-time Anathema start");
    }
    let entry = variable(&load_option(
        LABEL,
        loader.partition,
        loader.first_lba,
        loader.sectors,
        guid,
        OWN_PATH,
    ));
    if vars
        .get(&format!("Boot{n:04X}"))
        .is_some_and(|v| *v != entry)
    {
        return Err("existing Anathema entry differs");
    }
    let wanted = wanted_order(&order, n, order[rank], macos);
    let cfg = settings(&loader, &loader.label, macos);
    let name = cfg.lines().nth(1).unwrap().trim_start_matches("name=");
    println!(
        "Boot{n:04X}\n{}\n{}",
        hex(&entry),
        hex(&order_bytes(&raw[..4], &wanted))
    );
    println!("{WHICH_SYSTEM}");
    println!("1  {}", start_label(name, false));
    println!("2  {}", start_label(name, true));
    print!("{cfg}");
    Ok(())
}

fn main() {
    if let Err(reason) = run() {
        eprintln!("{reason}");
        std::process::exit(1);
    }
}
