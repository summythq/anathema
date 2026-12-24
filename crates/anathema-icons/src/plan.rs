//! What is drawn, and which entries an account gets for it. No macOS calls here, so all of it is tested anywhere.

use crate::ident::{self, Id};
use crate::index::Entry;
use std::collections::{HashMap, HashSet};

/// An app or a page of System Settings, with what its names are made of.
#[derive(Clone, Debug, PartialEq)]
pub struct Bundle {
    pub path: String,
    /// `CFBundleIdentifier`, for the pages of System Settings; empty for apps
    pub id: String,
    /// when the bundle's folder was last changed
    pub secs: i64,
    pub nanos: u32,
}

/// The list kept beside the pictures: the bundles as they were when they were drawn. An installation copies them to another
/// disk, where their names are others.
pub fn list(b: &[Bundle]) -> String {
    b.iter().map(|b| format!("{}\t{}\t{}\t{}\n", b.secs, b.nanos, b.id, b.path)).collect()
}

pub fn parse(text: &str) -> Vec<Bundle> {
    let line = |l: &str| {
        let mut p = l.splitn(4, '\t');
        Some(Bundle { secs: p.next()?.parse().ok()?, nanos: p.next()?.parse().ok()?, id: p.next()?.into(), path: p.next()?.into() })
    };
    text.lines().filter_map(line).collect()
}

/// The name an app or a page has by its path.
pub fn path_name(b: &Bundle) -> Option<Id> {
    Some(ident::by_url(&format!("{}/", ident::file_url(&b.path)?), b.secs, b.nanos))
}

/// A name that is no bundle's: a type, such as a folder or a symbol in System Settings. Those carry the mark of a
/// version 3 UUID, a bundle's name (two of them, XORed) doesn't.
fn is_type(id: &Id) -> bool {
    id[6] >> 4 == 3 && id[8] >> 6 == 2
}

/// The part of root's index that every account may have: the bundles we asked for and icons of types, whose pictures exist.
/// Whatever else some service had drawn as root stays out.
pub fn shared(all: &[Entry], drawn: &[Bundle], exists: impl Fn(&Id) -> bool) -> Vec<Entry> {
    let ours: Vec<Id> = drawn.iter().filter_map(path_name).collect();
    all.iter().filter(|e| (ours.contains(&e.id()) || is_type(&e.id())) && exists(&e.picture())).cloned().collect()
}

/// An account's entries on this disk. `drawn` is how the bundles were when `shared` was drawn, `now` finds how a path is
/// today: its date and its file reference URL. A bundle changed since then is left out and drawn as always. Dates are
/// compared in whole seconds, since a copy may lose the rest.
pub fn for_account(shared: &[Entry], drawn: &[Bundle], now: impl Fn(&str) -> Option<(i64, u32, Option<String>)>) -> Vec<Entry> {
    let mut by_name: HashMap<Id, Vec<&Entry>> = HashMap::new();
    for e in shared {
        by_name.entry(e.id()).or_default().push(e);
    }
    let mut out = Vec::new();
    for b in drawn {
        let (Some(url), Some(entries)) = (ident::file_url(&b.path), path_name(b).and_then(|n| by_name.get(&n))) else { continue };
        let Some((secs, nanos, reference)) = now(&b.path).filter(|n| n.0 == b.secs) else { continue };
        let mut names = vec![ident::by_url(&format!("{url}/"), secs, nanos), ident::by_url(&url, secs, nanos)];
        names.extend(reference.map(|r| ident::by_url(&r, secs, nanos)));
        if !b.id.is_empty() {
            names.push(ident::by_bundle_id(&b.id));
        }
        for n in names {
            for e in entries {
                let e = e.always_valid().renamed(n);
                out.extend(e.other_look());
                out.push(e);
            }
        }
    }
    out.extend(shared.iter().filter(|e| is_type(&e.id())).cloned());
    out
}

/// An account's index after ours were added. Everything it had (`late` is what its service wrote last) stays, and in front,
/// where it answers first. After a
/// system update (`same_build` false) its entries for names we bring are left out: they would go on showing old pictures.
pub fn merge(theirs: &[Entry], late: &[Entry], ours: &[Entry], same_build: bool) -> Vec<Entry> {
    let new: HashSet<Id> = if same_build { HashSet::new() } else { ours.iter().map(|e| e.id()).collect() };
    let mut out: Vec<Entry> = late.iter().chain(theirs).filter(|e| !new.contains(&e.id())).cloned().collect();
    out.extend_from_slice(ours);
    out
}

/// The language in the service's note (`__cache_info__`).
pub fn language(note: &[u8]) -> Option<String> {
    let p = plist::Value::from_reader(std::io::Cursor::new(note)).ok()?;
    Some(p.as_dictionary()?.get("language")?.as_string()?.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::{read, tests::entry, write};

    fn bundle(path: &str, id: &str) -> Bundle {
        Bundle { path: path.into(), id: id.into(), secs: 1_796_594_400, nanos: 500_000_000 }
    }

    #[test]
    fn list_round_trip() {
        let b = vec![bundle("/System/Applications/App Store.app", ""), bundle("/S/Wi-Fi.appex", "com.apple.wifi")];
        assert_eq!(parse(&list(&b)), b);
        assert!(parse("nonsense\n1\t2\n").is_empty());
    }

    /// Drawn on the stick, used on the installed disk: other folder numbers, dates without fractions.
    #[test]
    fn names_on_another_disk() {
        let mail = bundle("/System/Applications/Mail.app", "");
        let page = bundle("/System/Library/ExtensionKit/Extensions/Date.appex", "com.apple.Date");
        let gone = bundle("/System/Applications/Gone.app", "");
        let changed = bundle("/System/Applications/Changed.app", "");
        let drawn = [mail.clone(), page.clone(), gone.clone(), changed.clone()];
        let folder = ident::by_bundle_id("a type");
        let mut all: Vec<Entry> = drawn.iter().enumerate().map(|(i, b)| entry(path_name(b).unwrap(), 128.0, 1, i as u8)).collect();
        all.push(entry(path_name(&mail).unwrap(), 32.0, 1, 10));
        all.push(entry(folder, 32.0, 1, 11));
        let private = ident::by_url("file:///Users/ada/Secret.app/", 1, 0);
        all.push(entry(private, 32.0, 1, 12));
        all.push(entry(path_name(&mail).unwrap(), 16.0, 1, 99)); // its picture is missing

        let s = shared(&all, &drawn, |p| p[0] != 99);
        assert!(s.iter().all(|e| e.id() != private && e.picture()[0] != 99));
        assert_eq!(s.len(), 6);

        let now = |p: &str| match p {
            p if p.contains("Gone") => None,
            p if p.contains("Changed") => Some((1_796_594_401, 0, None)),
            p => Some((1_796_594_400, 0, Some(format!("file:///.file/id=6571367.{}/", p.len())))),
        };
        let mine = read(&write(&for_account(&s, &drawn, now))).unwrap();
        let has = |id: Id| mine.iter().filter(|e| e.id() == id).map(|e| e.picture()[0]).collect::<Vec<_>>();
        let at = |u: &str| ident::by_url(u, 1_796_594_400, 0);
        for u in ["file:///System/Applications/Mail.app/", "file:///System/Applications/Mail.app", "file:///.file/id=6571367.29/"] {
            assert_eq!(has(at(u)), [0, 10], "{u}");
        }
        assert_eq!(has(ident::by_bundle_id("com.apple.Date")), [1]);
        assert_eq!(has(folder), [11]);
        assert_eq!(mine.len(), 2 * 3 + 4 + 1);
        assert!(!mine.iter().any(|e| matches!(e.picture()[0], 2 | 3)), "gone or changed since");
    }

    /// An account that has icons of its own, as every account from before this job: nothing of it is lost or answered
    /// differently, only what it lacks is added.
    #[test]
    fn an_account_with_its_own() {
        let mail = |points, picture| entry(ident::by_bundle_id("mail"), points, 1, picture);
        let theirs = [mail(32.0, 1), entry(ident::by_bundle_id("an app of hers"), 128.0, 1, 2)];
        let ours = [mail(32.0, 50), mail(128.0, 51).always_valid()];
        let pictures = |v: Vec<Entry>| read(&write(&v)).unwrap().iter().map(|e| e.picture()[0]).collect::<Vec<_>>();
        assert_eq!(pictures(merge(&theirs, &[], &ours, true)), [1, 2, 51]);
        assert_eq!(read(&write(&merge(&theirs, &[], &ours, true))).unwrap()[..2], theirs, "hers unchanged to the byte");
        assert_eq!(pictures(merge(&theirs, &[mail(32.0, 9)], &ours, true)), [9, 2, 51], "what her service wrote last");
        assert_eq!(pictures(merge(&theirs, &[], &ours, false)), [2, 50, 51], "after a system update");
        // given twice, nothing changes
        let once = read(&write(&merge(&theirs, &[], &ours, true))).unwrap();
        assert_eq!(read(&write(&merge(&once, &[], &ours, true))).unwrap(), once);
    }

    #[test]
    fn notes() {
        let note = |l: &str| format!("<plist version=\"1.0\"><dict><key>ProductBuildVersion</key><string>26C62</string><key>language</key><string>{l}</string></dict></plist>");
        assert_eq!(language(note("de").as_bytes()).as_deref(), Some("de"));
        assert_eq!(language(b"nonsense"), None);
    }
}
