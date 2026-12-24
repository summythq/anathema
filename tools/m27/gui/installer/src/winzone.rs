//! The time zone Windows is set to, read from its SYSTEM registry file (the "regf" format): only the few records on
//! the way to TimeZoneKeyName. Every offset is checked, so a damaged file gives nothing rather than a crash.

/// Records live in "cells" after a 4096 byte header; a cell starts with its size.
fn cell(hive: &[u8], offset: u32) -> Option<&[u8]> {
    let at = 0x1000usize.checked_add(offset as usize)?;
    let size = i32::from_le_bytes(hive.get(at..at + 4)?.try_into().ok()?).unsigned_abs() as usize;
    hive.get(at + 4..at.checked_add(size)?)
}

fn u16_at(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?))
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

/// A name, stored as ASCII when flagged so, else as UTF-16.
fn name(b: &[u8], ascii: bool) -> String {
    if ascii {
        b.iter().map(|&c| c as char).collect()
    } else {
        String::from_utf16_lossy(&b.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect::<Vec<_>>())
    }
}

/// The key named `want` in the list of subkeys at `list`.
fn in_list(hive: &[u8], list: u32, want: &str, depth: u8) -> Option<u32> {
    let l = cell(hive, list)?;
    let kind = l.get(..2)?;
    // "lf" and "lh" entries are 8 bytes (offset and hash), "li" and "ri" 4; "ri" points at more lists
    let step = if kind == b"lf" || kind == b"lh" { 8 } else { 4 };
    (0..u16_at(l, 2)? as usize).find_map(|i| {
        let at = u32_at(l, 4 + i * step)?;
        if kind == b"ri" {
            return (depth < 2).then(|| in_list(hive, at, want, depth + 1)).flatten();
        }
        let k = cell(hive, at)?;
        let len = u16_at(k, 0x48)? as usize;
        let ascii = u16_at(k, 2)? & 0x20 != 0;
        name(k.get(0x4c..0x4c + len)?, ascii).eq_ignore_ascii_case(want).then_some(at)
    })
}

fn subkey(hive: &[u8], key: u32, want: &str) -> Option<u32> {
    let k = cell(hive, key)?;
    (k.get(..2)? == b"nk").then_some(())?;
    in_list(hive, u32_at(k, 0x1c)?, want, 0)
}

/// A value's data: its bytes.
fn value<'a>(hive: &'a [u8], key: u32, want: &str) -> Option<&'a [u8]> {
    let k = cell(hive, key)?;
    let (count, list) = (u32_at(k, 0x24)? as usize, cell(hive, u32_at(k, 0x28)?)?);
    (0..count.min(4096)).find_map(|i| {
        let v = cell(hive, u32_at(list, i * 4)?)?;
        let len = u16_at(v, 2)? as usize;
        let ascii = u16_at(v, 0x10)? & 1 != 0;
        if v.get(..2)? != b"vk" || !name(v.get(0x14..0x14 + len)?, ascii).eq_ignore_ascii_case(want) {
            return None;
        }
        let size = u32_at(v, 4)?;
        // up to four bytes are kept in place of the offset
        if size & 0x8000_0000 != 0 {
            v.get(8..8 + (size & 0x7fff_ffff).min(4) as usize)
        } else {
            cell(hive, u32_at(v, 8)?)?.get(..size as usize)
        }
    })
}

/// "Eastern Standard Time", from the control set Windows starts with.
pub fn time_zone(hive: &[u8]) -> Option<String> {
    (hive.get(..4)? == b"regf").then_some(())?;
    let root = u32_at(hive, 0x24)?;
    let current = subkey(hive, root, "Select").and_then(|s| value(hive, s, "Current")).and_then(|v| u32_at(v, 0)).unwrap_or(1);
    let mut key = subkey(hive, root, &format!("ControlSet{current:03}"))?;
    for part in ["Control", "TimeZoneInformation"] {
        key = subkey(hive, key, part)?;
    }
    let text = name(value(hive, key, "TimeZoneKeyName")?, false);
    // Windows leaves rubbish after the end of the string
    let text = text.split('\0').next()?.trim().to_string();
    (!text.is_empty()).then_some(text)
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// A hive made here, holding just the keys that are read.
    pub fn hive(zone: &str) -> Vec<u8> {
        fn put(h: &mut Vec<u8>, data: Vec<u8>) -> u32 {
            let at = h.len() as u32 - 0x1000;
            let size = (data.len() + 4 + 7) / 8 * 8;
            h.extend((-(size as i32)).to_le_bytes());
            h.extend(&data);
            h.resize(0x1000 + at as usize + size, 0);
            at
        }
        fn value(h: &mut Vec<u8>, name: &str, data: &[u8]) -> u32 {
            let (size, at) = if data.len() <= 4 {
                let mut four = data.to_vec();
                four.resize(4, 0);
                (data.len() as u32 | 0x8000_0000, u32::from_le_bytes(four.try_into().unwrap()))
            } else {
                (data.len() as u32, put(h, data.to_vec()))
            };
            let mut v = vec![0u8; 0x14];
            v[..2].copy_from_slice(b"vk");
            v[2..4].copy_from_slice(&(name.len() as u16).to_le_bytes());
            v[4..8].copy_from_slice(&size.to_le_bytes());
            v[8..12].copy_from_slice(&at.to_le_bytes());
            v[0x10] = 1;
            v.extend(name.bytes());
            put(h, v)
        }
        fn key(h: &mut Vec<u8>, name: &str, keys: &[u32], values: &[u32]) -> u32 {
            let mut list = b"lf".to_vec();
            list.extend((keys.len() as u16).to_le_bytes());
            for k in keys {
                list.extend(k.to_le_bytes());
                list.extend([0u8; 4]);
            }
            let subkeys = put(h, list);
            let vlist = put(h, values.iter().flat_map(|v| v.to_le_bytes()).collect());
            let mut k = vec![0u8; 0x4c];
            k[..2].copy_from_slice(b"nk");
            k[2] = 0x20;
            k[0x1c..0x20].copy_from_slice(&subkeys.to_le_bytes());
            k[0x24..0x28].copy_from_slice(&(values.len() as u32).to_le_bytes());
            k[0x28..0x2c].copy_from_slice(&vlist.to_le_bytes());
            k[0x48..0x4a].copy_from_slice(&(name.len() as u16).to_le_bytes());
            k.extend(name.bytes());
            put(h, k)
        }
        let mut h = vec![0u8; 0x1000 + 0x20];
        h[..4].copy_from_slice(b"regf");
        let utf16: Vec<u8> = format!("{zone}\0junk").encode_utf16().flat_map(u16::to_le_bytes).collect();
        let v = value(&mut h, "TimeZoneKeyName", &utf16);
        let info = key(&mut h, "TimeZoneInformation", &[], &[v]);
        let control = key(&mut h, "Control", &[info], &[]);
        let set = key(&mut h, "ControlSet002", &[control], &[]);
        let current = value(&mut h, "Current", &2u32.to_le_bytes());
        let select = key(&mut h, "Select", &[], &[current]);
        let root = key(&mut h, "ROOT", &[set, select], &[]);
        h[0x24..0x28].copy_from_slice(&root.to_le_bytes());
        h
    }

    #[test]
    fn the_zone_of_the_current_control_set_is_read() {
        assert_eq!(time_zone(&hive("Eastern Standard Time")).as_deref(), Some("Eastern Standard Time"));
    }

    #[test]
    fn a_damaged_file_gives_nothing() {
        let good = hive("Eastern Standard Time");
        for cut in (0..good.len()).step_by(7) {
            let _ = time_zone(&good[..cut]);
        }
        for i in (0x20..good.len()).step_by(3) {
            let mut bad = good.clone();
            bad[i] ^= 0xff;
            let _ = time_zone(&bad);
        }
        assert_eq!(time_zone(b"nonsense"), None);
    }
}
