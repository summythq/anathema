//! Device names from a local pci.ids / usb.ids (the hwdata format). Nothing is downloaded: the tool looks only at the
//! file it is given, or at the copies Linux distributions install.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

#[derive(Debug, Default)]
pub struct IdNames {
    vendors: HashMap<u16, String>,
    devices: HashMap<(u16, u16), String>,
}

impl IdNames {
    /// Parses the vendor and device lines; subsystem lines and the class lists at the end are skipped
    pub fn parse(text: &str) -> Self {
        let mut n = IdNames::default();
        let mut vendor: Option<u16> = None;
        for line in text.lines() {
            if line.starts_with('#') || line.trim().is_empty() {
                continue;
            }
            let hex4 = |s: &str| s.get(..4).and_then(|h| u16::from_str_radix(h, 16).ok());
            if let Some(rest) = line.strip_prefix('\t') {
                if rest.starts_with('\t') {
                    continue;
                }
                if let (Some(v), Some(d)) = (vendor, hex4(rest)) {
                    n.devices.insert((v, d), rest[4..].trim().to_string());
                }
            } else {
                // "C 0c  Serial bus controller" starts the class lists (pci.ids), other upper-case keys the extra
                // tables of usb.ids: no more vendors after those
                vendor = hex4(line).filter(|_| line.as_bytes().get(4) == Some(&b' '));
                if let Some(v) = vendor {
                    n.vendors.entry(v).or_insert_with(|| line[4..].trim().to_string());
                }
            }
        }
        n
    }

    pub fn load(path: &Path) -> Option<Self> {
        let bytes = std::fs::read(path).ok()?;
        Some(Self::parse(&String::from_utf8_lossy(&bytes)))
    }

    /// The given file, or the first system copy that exists
    pub fn find(given: Option<&Path>, file: &str) -> Option<(Self, PathBuf)> {
        let candidates: Vec<PathBuf> = match given {
            Some(p) => vec![p.to_path_buf()],
            None => ["/usr/share/hwdata", "/usr/share/misc", "/usr/share"].iter().map(|d| Path::new(d).join(file)).collect(),
        };
        candidates.into_iter().find_map(|p| Self::load(&p).map(|n| (n, p)))
    }

    pub fn vendor(&self, v: u16) -> Option<&str> {
        self.vendors.get(&v).map(String::as_str)
    }

    /// "Vendor Device" when both are known
    pub fn name(&self, v: u16, d: u16) -> Option<String> {
        let dev = self.devices.get(&(v, d))?;
        Some(match self.vendor(v) {
            Some(vn) => format!("{} {}", short_vendor(vn), dev),
            None => dev.clone(),
        })
    }
}

/// "Intel Corporation" -> "Intel", "Realtek Semiconductor Co., Ltd." -> "Realtek", "Red Hat, Inc." -> "Red Hat"
pub fn short_vendor(v: &str) -> String {
    const FILLER: &[&str] =
        &["Inc.", "Inc", "Corporation", "Corp.", "Co.", "Ltd.", "Limited", "Semiconductor", "Technology", "Technologies", "Electronics"];
    let head = v.split(',').next().unwrap_or(v);
    let mut words: Vec<&str> = head.split_whitespace().collect();
    while words.len() > 1 && FILLER.contains(words.last().unwrap()) {
        words.pop();
    }
    words.join(" ")
}
