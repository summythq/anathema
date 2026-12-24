//! The names macOS 27.3 files an app's icons under. Programs name the same app differently, and each way has its own name:
//! the Dock by its path with a slash at the end, the Apps launcher without, Finder by the number of its folder on the disk.

use sha2::{Digest, Sha256};
use std::fmt::Write;

pub type Id = [u8; 16];

/// Seconds from 1970 to 2001, where macOS's dates begin.
const EPOCH_2001: i64 = 978_307_200;

/// A name-based UUID: SHA-256 folded to 16 bytes, with the marks of version 3.
fn uuid(bytes: &[u8]) -> Id {
    let h = Sha256::digest(bytes);
    let mut u: Id = std::array::from_fn(|i| h[i] ^ h[i + 16]);
    u[6] = u[6] & 0x0F | 0x30;
    u[8] = u[8] & 0x3F | 0x80;
    u
}

/// The name of a bundle asked for by URL, whose folder was last changed at `secs` + `nanos` (Unix time). A changed app has
/// another date and so another name: its old pictures are never found again.
pub fn by_url(url: &str, secs: i64, nanos: u32) -> Id {
    let date = (secs - EPOCH_2001) as f64 + nanos as f64 * 1e-9;
    let (a, b) = (uuid(url.as_bytes()), uuid(&date.to_le_bytes()));
    std::array::from_fn(|i| a[i] ^ b[i])
}

/// The name of a bundle asked for by its identifier, as System Settings does for its pages.
pub fn by_bundle_id(id: &str) -> Id {
    uuid(format!("ISBundleIdentifierIcon/{id}").as_bytes())
}

/// `file://` and the path, without a slash at the end. None for a path with a character whose escaping we haven't seen
/// macOS do: such an app keeps the names the icon service gave it.
pub fn file_url(path: &str) -> Option<String> {
    let mut s = String::from("file://");
    for c in path.trim_end_matches('/').bytes() {
        match c {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'/' | b'.' | b'-' | b'_' => s.push(c as char),
            b' ' => s.push_str("%20"),
            _ => return None,
        }
    }
    path.starts_with('/').then_some(s)
}

/// `7DD939DA-3C30-...`, as picture files are called.
pub fn text(id: &Id) -> String {
    let mut s = String::new();
    for (i, b) in id.iter().enumerate() {
        if matches!(i, 4 | 6 | 8 | 10) {
            s.push('-');
        }
        let _ = write!(s, "{b:02X}");
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Values the icon service of macOS 27.3 gave for Mail.
    #[test]
    fn names_as_macos_gives_them() {
        let url = file_url("/System/Applications/Mail.app/").unwrap();
        let id = |u: &str| text(&by_url(u, 1_796_594_400, 0));
        assert_eq!(id(&format!("{url}/")), "7DD939DA-3C30-02AC-0C7B-58810A349C71");
        assert_eq!(id(&url), "74093C90-5132-0ACB-2A1A-4FC12E7F8CEE");
        assert_eq!(id("file:///.file/id=6571367.390008/"), "9F82BDCE-C515-08E9-0FA8-219EC5B1774C");
        assert_eq!(text(&by_bundle_id("com.apple.LoginItems-Settings.extension")), "3B026313-9198-343B-902F-EFC018BFD36F");
        assert_ne!(by_url(&url, 1_796_594_400, 1_000_000), by_url(&url, 1_796_594_400, 0));
    }

    #[test]
    fn escapes() {
        assert_eq!(file_url("/System/Applications/App Store.app").unwrap(), "file:///System/Applications/App%20Store.app");
        assert_eq!(file_url("/Applications/B\u{fc}cher.app"), None);
        assert_eq!(file_url("relative.app"), None);
    }
}
