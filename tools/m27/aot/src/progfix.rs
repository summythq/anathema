//! Changes to single programs of macOS 27, made before they are lifted: in their arm64 code, where each one checks the
//! bytes first (a build where they moved is translated as it is, with a warning), or in what they import.

/// mds opens the files of an index itself only under five path prefixes, and refuses anything else that lies on the
/// volume of `/` or of /System/Volumes/Data (EPERM). A Mac's `/` is the sealed system volume, whose index is kept under
/// /private/var/db. Here `/` is one writable volume, and its index is in /.Spotlight-V100: mds could neither write nor
/// read VolumeConfiguration.plist there, so it started a new index at every boot and left the old ones on the disk.
/// The prefix /System/Volumes/Data/private/var/db/Spotlight/, which doesn't exist here, becomes /.Spotlight-V100/,
/// the end of the first prefix's string.
const MDS: [(&[u32], &[u32]); 1] = [(
    // mov w9, #46 (length); adrp x10, page; add x10, x10, #0x8fe
    &[0x5280_05c9, 0xf000_0c0a, 0x9123_f94a],
    // mov w9, #17; the same page; add x10, x10, #0x898
    &[0x5280_0229, 0xf000_0c0a, 0x9122_614a],
)];

/// iconservicesd writes the pictures of all icons that iconservicesagent drew, on one queue of background class. Such a
/// thread runs at priority 4: on a PC whose processors are all busy, as at a first login, it gets no time at all. The
/// pictures then reached /Library/Caches/com.apple.iconservices.store more than a minute late, and the Dock, which waits
/// for them, with them. A Mac hands work of this class to its efficiency cores. The writing itself is some 2 ms a picture.
const ICONSERVICESD: [(&str, &str); 1] = [("_dispatch_queue_attr_make_with_qos_class", "_aot_queue_attr_awaited")];

/// The function of the runtime (rt/aot_rt.c) that the program signed as `ident` calls instead of one it imports.
pub fn import(ident: Option<&str>, name: &str) -> Option<&'static str> {
    let changes: &[(&str, &'static str)] = match ident {
        Some("com.apple.iconservicesd") => &ICONSERVICESD,
        _ => return None,
    };
    changes.iter().find(|c| c.0 == name).map(|c| c.1)
}

/// Applies the changes for the program signed as `ident`. `Err` says what was not found.
pub fn apply(ident: Option<&str>, data: &mut [u8]) -> Result<usize, String> {
    let fixes: &[(&[u32], &[u32])] = match ident {
        Some("com.apple.mds") => &MDS,
        _ => return Ok(0),
    };
    for (old, new) in fixes {
        let bytes = |w: &[u32]| w.iter().flat_map(|x| x.to_le_bytes()).collect::<Vec<u8>>();
        let (old, new) = (bytes(old), bytes(new));
        let at: Vec<usize> = data.windows(old.len()).enumerate().filter(|(i, w)| i % 4 == 0 && *w == old).map(|(i, _)| i).collect();
        let [at] = at[..] else {
            return Err(format!("{}: site found {} times, not changed", ident.unwrap_or(""), at.len()));
        };
        data[at..at + new.len()].copy_from_slice(&new);
    }
    Ok(fixes.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn code(w: &[u32]) -> Vec<u8> {
        w.iter().flat_map(|x| x.to_le_bytes()).collect()
    }

    #[test]
    fn only_iconservicesd_gets_its_queue_out_of_the_background() {
        let make = "_dispatch_queue_attr_make_with_qos_class";
        assert_eq!(import(Some("com.apple.iconservicesd"), make), Some("_aot_queue_attr_awaited"));
        assert_eq!(import(Some("com.apple.iconservicesd"), "_dispatch_queue_create"), None);
        assert_eq!(import(Some("com.apple.iconservicesagent"), make), None);
        assert_eq!(import(None, make), None);
    }

    #[test]
    fn mds_may_keep_the_index_of_the_root_volume() {
        // the string the changed `add` points into: 20 bytes past the first prefix is the new one, 17 bytes long
        let first = "/System/Volumes/Data/.Spotlight-V100/";
        assert_eq!(&first[0x898 - 0x884..], "/.Spotlight-V100/");
        assert_eq!(first.len() - (0x898 - 0x884), 17);
        let nop = 0xd503_201f;
        let mut d = code(&[nop, MDS[0].0[0], MDS[0].0[1], MDS[0].0[2], nop]);
        let same = d.clone();
        assert_eq!(apply(Some("com.apple.mds_stores"), &mut d), Ok(0));
        assert_eq!(d, same);
        assert_eq!(apply(Some("com.apple.mds"), &mut d), Ok(1));
        assert_eq!(d, code(&[nop, MDS[0].1[0], MDS[0].1[1], MDS[0].1[2], nop]));
        assert!(apply(Some("com.apple.mds"), &mut d).is_err(), "another build's code is left alone");
    }
}
