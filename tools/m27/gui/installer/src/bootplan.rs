//! Firmware-independent parts of the installer, also built on Windows by the partition installer.

/// non-volatile, boot service and runtime access: what the firmware keeps across restarts
pub const ATTRIBUTES: u32 = 0x07;
pub const LOADER_PATH: &str = "\\EFI\\BOOT\\BOOTX64.EFI";
/// Our entry beside another system starts the start menu, which starts what the person chose. The loader itself is at
/// `\EFI\Anathema\BOOTX64.EFI`, where the updater looks for it; the menu is also at the removable path, so that a
/// firmware which picks the drive by itself lands in it too.
pub const OWN_PATH: &str = "\\EFI\\Anathema\\menu.efi";

/// An EFI_LOAD_OPTION for a file on a GPT partition: active, the label, then a hard drive device path (the partition
/// by number, place, size and unique id) and the file's path.
pub fn load_option(label: &str, partition: u32, first_lba: u64, sectors: u64, unique: [u8; 16], path: &str) -> Vec<u8> {
    let mut list = Vec::new();
    // media, hard drive: number, start, size, signature, MBR type 2 (GPT), signature type 2 (a GUID)
    list.extend([4u8, 1, 42, 0]);
    list.extend(partition.to_le_bytes());
    list.extend(first_lba.to_le_bytes());
    list.extend(sectors.to_le_bytes());
    list.extend(unique);
    list.extend([2u8, 2]);
    // media, file path
    let file: Vec<u8> = path.encode_utf16().chain([0]).flat_map(|u| u.to_le_bytes()).collect();
    list.extend([4u8, 4]);
    list.extend(((file.len() + 4) as u16).to_le_bytes());
    list.extend(&file);
    // end of the device path
    list.extend([0x7f, 0xff, 4, 0]);
    let mut v = Vec::new();
    v.extend(1u32.to_le_bytes());
    v.extend((list.len() as u16).to_le_bytes());
    v.extend(label.encode_utf16().chain([0]).flat_map(|u| u.to_le_bytes()));
    v.extend(list);
    v
}

pub const LABEL: &str = "Anathema";

/// The label and the device path nodes (type, subtype, data) of an EFI_LOAD_OPTION. None when it is not one.
pub fn parse_option(value: &[u8]) -> Option<(String, Vec<(u8, u8, Vec<u8>)>)> {
    let list_len = u16::from_le_bytes([*value.get(4)?, *value.get(5)?]) as usize;
    let mut label = Vec::new();
    let mut at = 6;
    loop {
        let u = u16::from_le_bytes([*value.get(at)?, *value.get(at + 1)?]);
        at += 2;
        if u == 0 {
            break;
        }
        label.push(u);
    }
    let list = value.get(at..at + list_len)?;
    let (mut nodes, mut i) = (Vec::new(), 0);
    while i + 4 <= list.len() {
        let len = u16::from_le_bytes([list[i + 2], list[i + 3]]) as usize;
        if len < 4 || i + len > list.len() {
            return None;
        }
        if list[i] == 0x7f {
            break;
        }
        nodes.push((list[i], list[i + 1], list[i + 4..i + len].to_vec()));
        i += len;
    }
    Some((String::from_utf16_lossy(&label), nodes))
}

/// The unique id of the GPT partition a load option starts from, when it names one.
pub fn partition_of(nodes: &[(u8, u8, Vec<u8>)]) -> Option<[u8; 16]> {
    nodes.iter().find(|n| n.0 == 4 && n.1 == 1 && n.2.len() == 38 && matches!(n.2[37], 1 | 2)).map(|n| n.2[20..36].try_into().unwrap())
}

/// The numbers in a BootOrder variable's file (attributes, then 16-bit numbers).
pub fn parse_order(file: &[u8]) -> Vec<u16> {
    file.get(4..).unwrap_or_default().chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect()
}

pub fn order_bytes(attributes: &[u8], order: &[u16]) -> Vec<u8> {
    let mut v = attributes.to_vec();
    v.extend(order.iter().flat_map(|n| n.to_le_bytes()));
    v
}

/// Another system's loader, found as a file on a boot partition that is still there.
#[derive(Clone, Debug)]
pub struct Loader {
    /// what its entry is called when one has to be made
    pub label: String,
    pub partition: u32,
    pub first_lba: u64,
    pub sectors: u64,
    pub unique: [u8; 16],
    /// with backslashes, from the root of the partition
    pub path: String,
    /// on a drive with an old MBR table: `unique` is then the drive's 4-byte signature
    pub mbr: bool,
}

pub fn file_path(nodes: &[(u8, u8, Vec<u8>)]) -> Option<String> {
    let n = nodes.iter().find(|n| n.0 == 4 && n.1 == 4)?;
    Some(String::from_utf16_lossy(&n.2.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect::<Vec<_>>()).trim_end_matches('\0').to_string())
}

/// What is written to an efivarfs file: the attributes, then the value.
pub fn variable(value: &[u8]) -> Vec<u8> {
    let mut v = ATTRIBUTES.to_le_bytes().to_vec();
    v.extend(value);
    v
}

/// `start.cfg`, as the start menu reads it.
pub fn settings(other: &Loader, name: &str, macos_first: bool) -> String {
    let part: String = other.unique.iter().map(|b| format!("{b:02x}")).collect();
    let name: String = name.chars().filter(|c| c.is_ascii() && !c.is_ascii_control()).take(64).collect();
    // the menu draws ASCII only, and refuses settings with no name in them
    let name = if name.trim().is_empty() { "the other system".to_string() } else { name };
    // an entry can name its file without the first backslash; the menu takes that for a damaged file
    format!("default={}\nname={name}\npart={part}\npath=\\{}\n", if macos_first { "macos" } else { "other" }, other.path.trim_start_matches('\\'))
}

/// Both installers preview or apply this exact order.
pub fn wanted_order(before: &[u16], ours_n: u16, other_n: u16, macos_first: bool) -> Vec<u16> {
    let rest: Vec<u16> = before.iter().copied().filter(|n| *n != ours_n && *n != other_n).collect();
    if macos_first { [vec![ours_n, other_n], rest].concat() } else { [vec![other_n], rest, vec![ours_n]].concat() }
}

pub const WHICH_SYSTEM: &str = "Which system should start when you turn on this PC?";

pub fn start_label(other: &str, macos: bool) -> String {
    if macos {
        format!("macOS. Pick {other} in the boot menu when you want it.")
    } else {
        format!("{other}. For macOS, choose Anathema in the boot menu, then macOS within five seconds.")
    }
}
