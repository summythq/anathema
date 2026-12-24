//! The machine's UUID: the device tree's /efi/platform system-id and /options platform-uuid, which macOS shows as
//! IOPlatformUUID and returns from gethostuuid(). It has to stay the same from boot to boot, as on a Mac: the user's
//! data-protection keychain lives in ~/Library/Keychains/<this UUID>/, and the user's key bag is looked up by it, so a
//! new value at each boot strands both (a new key bag and an empty keychain at every login).

/// Where the UUID came from, for the boot log.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// the board's SMBIOS system UUID (type 1), as a Mac's firmware gives it
    Smbios,
    /// the one this loader made at an earlier boot and kept in NVRAM (the board gives none)
    Saved,
    /// made now; the caller keeps it in NVRAM
    New,
}

/// SMBIOS type 1 UUID in the byte order of its text form (RFC 4122, what dmidecode prints): SMBIOS 2.6 and later
/// store the first three fields little-endian. None when the table has no type 1 entry or its UUID tells nothing
/// (all 00 = not set, all FF = not present, per the SMBIOS spec).
pub fn smbios_system_uuid(table: &[u8]) -> Option<[u8; 16]> {
    let mut at = 0;
    while let (Some(&kind), Some(&len)) = (table.get(at), table.get(at + 1)) {
        let len = len as usize;
        let end = (len >= 4).then(|| table.get(at + len..)).flatten()?.windows(2).position(|w| w == [0, 0])?;
        if kind == 1 && len >= 0x18 {
            let mut u: [u8; 16] = table[at + 8..at + 24].try_into().ok()?;
            u[0..4].reverse();
            u[4..6].reverse();
            u[6..8].reverse();
            return useful(&u).then_some(u);
        }
        if kind == 127 {
            break;
        }
        at += len + end + 2;
    }
    None
}

fn useful(u: &[u8; 16]) -> bool {
    u.iter().any(|&b| b != u[0])
}

/// The UUID to give macOS: the board's, else the one kept in NVRAM, else `fresh` (random bytes, made a version 4
/// UUID here) for the caller to keep.
pub fn choose(smbios: Option<[u8; 16]>, saved: Option<&[u8]>, fresh: [u8; 16]) -> ([u8; 16], Source) {
    if let Some(u) = smbios.filter(useful) {
        return (u, Source::Smbios);
    }
    if let Some(u) = saved.and_then(|s| <[u8; 16]>::try_from(s).ok()).filter(useful) {
        return (u, Source::Saved);
    }
    let mut u = fresh;
    u[6] = (u[6] & 0x0f) | 0x40;
    u[8] = (u[8] & 0x3f) | 0x80;
    (u, Source::New)
}
