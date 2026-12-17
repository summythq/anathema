//! revoked.json: the signed list of withdrawn updates, published as the assets of the release tagged `revoked`
//! and checked before anything is installed. The Swift app implements the same rules.

use crate::manifest;
use crate::state::write_atomic;
use crate::updater::{copy_in, Updater};
use serde::Deserialize;
use std::fs;
use std::path::Path;

pub const COULD_NOT_CHECK: &str = "Anathema could not check whether this update was withdrawn. Try again later.";
pub const WITHDRAWN: &str = "This update was withdrawn.";
/// The list and its signature, next to the manifest in the staged folder.
pub const LIST: &str = "revoked.json";
pub const SIGNATURE: &str = "revoked.json.sig";
const SERIAL_MAX: u64 = 9_000_000_000_000_000;

/// `drivers` has no updates yet: its list is here so a later channel only has to ask.
#[derive(Debug, Clone, Copy)]
pub enum Channel {
    System,
    App,
    Drivers,
}

#[derive(Debug, Deserialize)]
pub struct Versions {
    system: Vec<String>,
    app: Vec<String>,
    drivers: Vec<String>,
}

#[derive(Debug, Deserialize)]
pub struct List {
    format: u32,
    kind: String,
    pub serial: u64,
    revoked: Versions,
}

impl List {
    pub fn withdraws(&self, channel: Channel, version: &str) -> bool {
        let list = match channel {
            Channel::System => &self.revoked.system,
            Channel::App => &self.revoked.app,
            Channel::Drivers => &self.revoked.drivers,
        };
        list.iter().any(|v| v == version)
    }
}

/// Only for bytes whose signature has already been checked.
pub fn parse(bytes: &[u8]) -> Result<List, String> {
    let l: List = serde_json::from_slice(bytes).map_err(|e| format!("not a list: {e}"))?;
    if l.format != 1 || l.kind != "revoked" {
        return Err("not a list of withdrawn updates".into());
    }
    if l.serial == 0 || l.serial > SERIAL_MAX {
        return Err(format!("bad serial {}", l.serial));
    }
    let v = &l.revoked;
    if let Some(bad) = v.system.iter().chain(&v.app).chain(&v.drivers).find(|v| manifest::parse_version(v).is_none()) {
        return Err(format!("bad version {bad:?}"));
    }
    Ok(l)
}

impl Updater<'_> {
    /// Ok only when the staged list is good, no older than one seen before, and does not name `version`.
    /// `incoming` is the root only folder the list is copied into before it is read. The error is for the user.
    pub(crate) fn check_revoked(&self, staged: &Path, incoming: &Path, channel: Channel, version: &str) -> Result<(), String> {
        let list = self.accept_list(staged, incoming).map_err(|e| {
            self.log(&format!("list of withdrawn updates refused: {e}"));
            COULD_NOT_CHECK.to_string()
        })?;
        if list.withdraws(channel, version) {
            return Err(WITHDRAWN.into());
        }
        Ok(())
    }

    fn accept_list(&self, staged: &Path, incoming: &Path) -> Result<List, String> {
        copy_in(staged, LIST, &incoming.join(LIST), manifest::MANIFEST_MAX)?;
        copy_in(staged, SIGNATURE, &incoming.join(SIGNATURE), 4096)?;
        let bytes = fs::read(incoming.join(LIST)).map_err(|e| e.to_string())?;
        let sig = fs::read(incoming.join(SIGNATURE)).map_err(|e| e.to_string())?;
        manifest::verify_signature(&bytes, &sig, &self.key)?;
        let list = parse(&bytes)?;
        // the highest serial accepted so far, so an older list cannot be shown again
        let path = self.paths.revoked_serial();
        let seen = match fs::read_to_string(&path) {
            Ok(s) => s.trim().parse::<u64>().map_err(|_| "the stored serial is damaged".to_string())?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => 0,
            Err(e) => return Err(format!("the stored serial could not be read: {e}")),
        };
        if list.serial < seen {
            return Err(format!("serial {} is older than {seen}", list.serial));
        }
        if list.serial > seen {
            write_atomic(&path, format!("{}\n", list.serial).as_bytes(), 0o600).map_err(|e| format!("could not store the serial: {e}"))?;
        }
        Ok(list)
    }
}
