//! The driver personalities a boot image offers IOKit: from the prelink info of an `xkc.bin`, or from folders of
//! kexts (a KDK's /System/Library/Extensions, our tools/m27/kext sources or their build output).

use crate::bundles::{find_bundles, read_info};
use crate::link::MAGIC;
use crate::plistxml::normalize;
use anathema_media::plist::{self, Value};
use anyhow::{bail, Context, Result};
use std::path::{Path, PathBuf};

/// Bundle ids of our own kexts start with this
pub const ANATHEMA_PREFIX: &str = "net.summyt.";

#[derive(Debug, Clone)]
pub struct Personality {
    /// bundle id of the kext whose Info.plist holds it
    pub kext: String,
    pub anathema: bool,
    pub name: String,
    pub provider: String,
    pub class: String,
    pub score: i32,
    pub category: String,
    pub dict: Vec<(String, Value)>,
}

impl Personality {
    pub fn get(&self, key: &str) -> Option<&Value> {
        self.dict.iter().find(|(k, _)| k == key).map(|(_, v)| v)
    }

    /// From one entry of IOKitPersonalities
    pub fn new(kext: &str, name: &str, v: &Value) -> Option<Self> {
        let d = v.as_dict()?;
        let s = |k: &str| d.iter().find(|(kk, _)| kk == k).and_then(|(_, v)| v.as_str()).map(str::to_string);
        let score = match d.iter().find(|(k, _)| k == "IOProbeScore").map(|(_, v)| v) {
            // plist integers are 64 bits; IOKit reads the score as an SInt32 (Apple writes -10000 as 2^64 - 10000)
            Some(Value::Int(i)) => *i as i32,
            Some(Value::Str(t)) => t.trim().parse().unwrap_or(0),
            _ => 0,
        };
        Some(Self {
            kext: kext.to_string(),
            anathema: kext.starts_with(ANATHEMA_PREFIX),
            name: name.to_string(),
            provider: s("IOProviderClass").unwrap_or_default(),
            class: s("IOClass").unwrap_or_default(),
            score,
            category: s("IOMatchCategory").unwrap_or_else(|| "IODefaultMatchCategory".into()),
            dict: d.to_vec(),
        })
    }
}

#[derive(Debug, Clone, Default)]
pub struct Catalog {
    /// where it came from, for the report
    pub label: String,
    /// bundle ids, in load order
    pub kexts: Vec<String>,
    pub personalities: Vec<Personality>,
}

impl Catalog {
    pub fn add_info(&mut self, info: &Value) {
        let Some(id) = info.get("CFBundleIdentifier").and_then(Value::as_str) else { return };
        if self.kexts.iter().any(|k| k == id) {
            return;
        }
        self.kexts.push(id.to_string());
        // OSKext reads KEY_x86_64 instead of KEY when the plist has one
        let pers = info.get("IOKitPersonalities_x86_64").or_else(|| info.get("IOKitPersonalities"));
        for (name, v) in pers.and_then(Value::as_dict).unwrap_or(&[]) {
            if let Some(p) = Personality::new(id, name, v) {
                self.personalities.push(p);
            }
        }
    }

    pub fn has_kext(&self, id: &str) -> bool {
        self.kexts.iter().any(|k| k == id)
    }
}

/// The prelink info plist inside an xkc.bin (layout in link.rs)
pub fn xkc_plist(xkc: &[u8]) -> Result<&[u8]> {
    let word = |i: usize| -> Result<u64> {
        Ok(u64::from_le_bytes(xkc.get(i * 8..i * 8 + 8).context("xkc.bin shorter than its header")?.try_into().unwrap()))
    };
    if word(0)? != MAGIC {
        bail!("not an xkc.bin (magic {:#x})", word(0)?);
    }
    let (off, len) = (64 + word(3)? as usize, word(4)? as usize);
    let p = xkc.get(off..off + len).context("prelink info beyond the end of xkc.bin")?;
    Ok(p.strip_suffix(&[0]).unwrap_or(p))
}

/// All kexts of a prelink info plist (`_PrelinkInfoDictionary`)
pub fn from_prelink_plist(text: &[u8], label: &str) -> Result<Catalog> {
    let text = std::str::from_utf8(text).context("prelink info is not utf-8")?;
    let root = normalize(plist::parse(text).context("parsing the prelink info")?);
    let list = root.get("_PrelinkInfoDictionary").and_then(Value::as_array).context("no _PrelinkInfoDictionary")?;
    let mut c = Catalog { label: label.to_string(), ..Default::default() };
    for info in list {
        c.add_info(info);
    }
    Ok(c)
}

pub fn from_xkc(path: &Path) -> Result<Catalog> {
    let data = std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
    from_prelink_plist(xkc_plist(&data)?, &path.display().to_string())
}

/// Bundle id and CFBundleVersion of every kext in an xkc.bin
pub fn xkc_versions(xkc: &[u8]) -> Result<Vec<(String, String)>> {
    let text = std::str::from_utf8(xkc_plist(xkc)?).context("prelink info is not utf-8")?;
    let root = normalize(plist::parse(text).context("parsing the prelink info")?);
    let list = root.get("_PrelinkInfoDictionary").and_then(Value::as_array).context("no _PrelinkInfoDictionary")?;
    let word = |i: &Value, k: &str| i.get(k).and_then(Value::as_str).map(str::to_string);
    Ok(list.iter().filter_map(|i| Some((word(i, "CFBundleIdentifier")?, word(i, "CFBundleVersion").unwrap_or_default()))).collect())
}

/// Every kext bundle under `roots`, plus source folders that hold an Info.plist directly (tools/m27/kext/X/Info.plist).
/// The first bundle id found wins, so list overrides first.
pub fn from_dirs(roots: &[PathBuf]) -> Result<Catalog> {
    let mut c = Catalog { label: roots.iter().map(|r| r.display().to_string()).collect::<Vec<_>>().join(" + "), ..Default::default() };
    for root in roots {
        if !root.is_dir() {
            bail!("{} is not a folder", root.display());
        }
        for (_, b) in find_bundles(std::slice::from_ref(root)) {
            c.add_info(&b.info);
        }
        let mut subs: Vec<PathBuf> = std::fs::read_dir(root)?.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
        subs.sort();
        for dir in [root.clone()].into_iter().chain(subs) {
            let pl = dir.join("Info.plist");
            if pl.is_file() && !dir.as_os_str().as_encoded_bytes().ends_with(b".kext") {
                if let Ok(info) = read_info(&pl) {
                    c.add_info(&info);
                }
            }
        }
    }
    Ok(c)
}
