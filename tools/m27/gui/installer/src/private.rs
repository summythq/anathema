//! What is about a person or their things and must not be in a log that stays behind (the boot partition's copy has no
//! encryption, and people post logs): names of the account, networks, serial numbers, addresses. It is left out as a line
//! is written. What support needs stays: models, sizes, chips, versions, error texts.

use crate::model::State;
use std::collections::BTreeSet;

/// How a kept log begins. The update helper empties logs of older installers, which have names in them, and knows
/// them by this being absent (crates/anathema-update/src/oldlog.rs has the same words).
pub const MARK: &str = "# Without names: ";
pub const HEADER: &str = "# Without names: account names, network names, serial numbers and addresses are left out of this log.\n";

const ACCOUNT: &str = "[account name]";
const NETWORK: &str = "[network name]";
const SERIAL: &str = "[serial number]";

/// Everything seen so far. Nothing is ever taken out: a network that is gone was still theirs.
#[derive(Default)]
pub struct Private {
    serials: BTreeSet<String>,
    /// the ones that were joined; those that were only in range are a neighbour's "ASUS" or "Samsung" and count on network lines alone
    networks: BTreeSet<String>,
    in_range: BTreeSet<String>,
    accounts: BTreeSet<String>,
}

fn add(to: &mut BTreeSet<String>, s: &str) {
    let s = s.trim();
    if s.chars().count() >= 2 && !to.contains(s) {
        to.insert(s.to_string());
    }
}

/// Longest first, so a name that contains another is hidden whole.
fn longest(of: &BTreeSet<String>) -> Vec<&String> {
    let mut v: Vec<&String> = of.iter().collect();
    v.sort_by_key(|s| std::cmp::Reverse(s.len()));
    v
}

impl Private {
    pub fn learn(&mut self, s: &State) {
        for d in s.disks.iter().chain(s.install.disk.iter()) {
            add(&mut self.serials, &d.serial);
        }
        let w = &s.net.wifi;
        for n in w.connected.iter().chain(w.joining.iter()) {
            add(&mut self.networks, n);
        }
        for n in &w.nets {
            add(&mut self.in_range, &n.ssid);
        }
        self.account(&s.install.user, &s.install.full_name);
    }

    /// The full name also in the forms it takes in messages (escaped quotes), and each of its words, with and without the
    /// marks around it.
    pub fn account(&mut self, user: &str, full_name: &str) {
        for n in [user, full_name] {
            add(&mut self.accounts, n);
            let shown = format!("{n:?}");
            add(&mut self.accounts, &shown[1..shown.len() - 1]);
        }
        for word in full_name.split_whitespace() {
            add(&mut self.accounts, word);
            add(&mut self.accounts, word.trim_matches(|c: char| !c.is_alphanumeric()));
        }
    }

    pub fn hide(&self, line: &str) -> String {
        let mut out = line.to_string();
        // the kernel says it of every USB device, phones too; "SerialNumber=3" is only a position
        if let Some(i) = out.find("SerialNumber: ") {
            out.truncate(i + "SerialNumber: ".len());
            out.push_str(SERIAL);
        }
        // a serial number stands inside longer names (by-id/nvme-MODEL_SERIAL); a short one only counts by itself
        for s in longest(&self.serials) {
            out = if s.len() >= 6 { replace(&out, s, SERIAL, false) } else { replace_word(&out, s, SERIAL) };
        }
        let low = out.to_lowercase();
        let about_wifi = low.contains("wifi") || low.contains("wi-fi");
        let networks = if about_wifi { self.networks.union(&self.in_range).cloned().collect() } else { self.networks.clone() };
        for s in longest(&networks) {
            out = replace_word(&out, s, NETWORK);
        }
        if about_wifi {
            // a network nobody has seen yet still stands between quotes there
            out = hide_quoted(&out);
        }
        out = hide_home(&out);
        for a in longest(&self.accounts) {
            out = replace_word(&out, a, ACCOUNT);
        }
        hide_addresses(&out)
    }
}

/// The arguments of a command as the log shows them.
pub fn shown_args(args: &[String]) -> String {
    let mut hide = false;
    let shown: Vec<&str> = args
        .iter()
        .map(|a| {
            let s = if hide { ACCOUNT } else { a.as_str() };
            hide = matches!(a.as_str(), "--user" | "--full-name") && !hide;
            s
        })
        .collect();
    shown.join(" ")
}

/// Whoever owns it: the folder after /Users/ is a name, also one of a single letter.
fn hide_home(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(i) = rest.find("Users/") {
        let (head, tail) = rest.split_at(i + "Users/".len());
        let end = tail.find(|c: char| c == '/' || c == '"' || c == '\'' || c == ':' || c == ',' || c.is_whitespace()).unwrap_or(tail.len());
        out.push_str(head);
        out.push_str(if end == 0 || matches!(&tail[..end], "Shared" | "Guest" | ".localized") || tail.starts_with('[') { &tail[..end] } else { ACCOUNT });
        rest = &tail[end..];
    }
    out + rest
}

/// `_` ends a word here: "anna_disk" has a name in it.
fn is_word(c: Option<char>) -> bool {
    c.is_some_and(|c| c.is_alphanumeric())
}

/// Only as a whole word: "al" must not be cut out of "failed".
fn replace_word(text: &str, word: &str, with: &str) -> String {
    replace(text, word, with, true)
}

/// What stands in for something hidden already is left alone, or an account called "name" would make a mess of it.
fn replace(text: &str, what: &str, with: &str, whole: bool) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(i) = rest.find(what) {
        if let Some((at, m)) = [ACCOUNT, NETWORK, SERIAL].iter().filter_map(|m| rest.find(m).map(|at| (at, m.len()))).min().filter(|(at, len)| *at <= i && i < at + len) {
            out.push_str(&rest[..at + m]);
            rest = &rest[at + m..];
            continue;
        }
        let before = rest[..i].chars().last().or(out.chars().last());
        let after = rest[i + what.len()..].chars().next();
        out.push_str(&rest[..i]);
        out.push_str(if whole && (is_word(before) || is_word(after)) { what } else { with });
        rest = &rest[i + what.len()..];
    }
    out + rest
}

fn hide_quoted(line: &str) -> String {
    let mut out = String::new();
    let mut parts = line.split('"');
    if let Some(first) = parts.next() {
        out.push_str(first);
    }
    for (k, p) in parts.enumerate() {
        // pieces at even positions after the first quote are inside quotes
        if k % 2 == 0 && line.matches('"').count() > k {
            out.push_str("\"[network name]");
        } else {
            out.push('"');
            out.push_str(p);
        }
    }
    out
}

/// MAC addresses (six pairs of hex digits) and IPv4 addresses.
fn hide_addresses(text: &str) -> String {
    let is_mac = |t: &str| {
        let p: Vec<&str> = t.split(|c| c == ':' || c == '-').collect();
        p.len() == 6 && p.iter().all(|x| x.len() == 2 && x.chars().all(|c| c.is_ascii_hexdigit()))
    };
    let is_v6 = |t: &str| {
        let g: Vec<&str> = t.split(':').collect();
        let hex = g.iter().all(|x| x.len() <= 4 && x.chars().all(|c| c.is_ascii_hexdigit()));
        hex && ((t.contains("::") && g.len() >= 3 && g.iter().any(|x| !x.is_empty())) || (g.len() == 8 && g.iter().all(|x| !x.is_empty())))
    };
    let is_ip = |t: &str| {
        let p: Vec<&str> = t.split('.').collect();
        p.len() == 4 && p.iter().all(|x| !x.is_empty() && x.len() <= 3 && x.chars().all(|c| c.is_ascii_digit()) && x.parse::<u16>().is_ok_and(|n| n <= 255))
    };
    let mut out = String::new();
    let mut tok = String::new();
    let flush = |tok: &mut String, out: &mut String| {
        if is_mac(tok) {
            out.push_str("[hardware address]");
        } else if is_v6(tok) {
            out.push_str("[network address]");
        } else if is_ip(tok) {
            out.push_str("[network address]");
        } else {
            out.push_str(tok);
        }
        tok.clear();
    };
    for c in text.chars() {
        if c.is_ascii_alphanumeric() || c == ':' || c == '-' || c == '.' {
            tok.push(c);
        } else {
            // a trailing full stop ends the sentence, not the address
            let dots = tok.len() - tok.trim_end_matches(['.', ':', '-']).len();
            let tail = tok.split_off(tok.len() - dots);
            flush(&mut tok, &mut out);
            out.push_str(&tail);
            out.push(c);
        }
    }
    let dots = tok.len() - tok.trim_end_matches(['.', ':', '-']).len();
    let tail = tok.split_off(tok.len() - dots);
    flush(&mut tok, &mut out);
    out.push_str(&tail);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Disk, WifiNet, WifiSecurity};

    fn state(serials: &[&str], joined: &str, in_range: &[&str], user: &str, full_name: &str) -> State {
        let mut s = State::default();
        s.disks = serials.iter().map(|n| Disk { serial: n.to_string(), ..crate::model::place_tests::gpt_disk(vec![], 1 << 38) }).collect();
        s.net.wifi.connected = Some(joined.to_string()).filter(|j| !j.is_empty());
        s.net.wifi.nets = in_range.iter().map(|n| WifiNet { ssid: n.to_string(), signal: 50, security: WifiSecurity::Open }).collect();
        (s.install.user, s.install.full_name) = (user.into(), full_name.into());
        s
    }
    fn knowing(s: State) -> Private {
        let mut p = Private::default();
        p.learn(&s);
        p
    }

    #[test]
    fn serials_networks_and_addresses_are_hidden() {
        let p = knowing(state(&["S4EVNX0M512345", "77"], "Linden House", &["Linden House", "Linden House Guest", "ASUS", ""], "maryam", ""));
        for (line, shown) in [
            ("wifi: joining \"Linden House\"", "wifi: joining \"[network name]\""),
            ("wifi: Linden House Guest is open", "wifi: [network name] is open"),
            ("Linden House is far", "[network name] is far"),
            ("wifi: joined \"Old Cafe\" with 3c:22:fb:0a:11:9c, got 192.168.1.42.", "wifi: joined \"[network name]\" with [hardware address], got [network address]."),
            ("a neighbour's network does not hide the ASUS mainboard", "a neighbour's network does not hide the ASUS mainboard"),
            ("erasing nvme-Samsung_SSD_970_S4EVNX0M512345_1 (serial S4EVNX0M512345)", "erasing nvme-Samsung_SSD_970_[serial number]_1 (serial [serial number])"),
            ("drive 77 has 1770 MiB", "drive [serial number] has 1770 MiB"),
            ("[    2.2] usb 1-1: SerialNumber: 00008030-001A2B3C4D5E6F", "[    2.2] usb 1-1: SerialNumber: [serial number]"),
            ("[    2.2] usb 1-1: New USB device strings: Mfr=1, Product=2, SerialNumber=3", "[    2.2] usb 1-1: New USB device strings: Mfr=1, Product=2, SerialNumber=3"),
            ("created the account maryam (maryam@home), failed to look at 1.2.3 or v10.0", "created the account [account name] ([account name]@home), failed to look at 1.2.3 or v10.0"),
            ("link-local fe80::1c2d:3e4f:5a6b:7c8d and 2001:db8::1, at 12:30:45", "link-local [network address] and [network address], at 12:30:45"),
            ("Samsung SSD 970 EVO, 500 GB, 0000:00:02.0: I/O error, sector 1234", "Samsung SSD 970 EVO, 500 GB, 0000:00:02.0: I/O error, sector 1234"),
        ] {
            assert_eq!(p.hide(line), shown);
            assert_eq!(p.hide(shown), shown, "hiding twice changes nothing");
        }
        assert_eq!(Private::default().hide("nothing here"), "nothing here");
    }

    #[test]
    fn odd_names_are_hidden_too() {
        for (user, full) in [
            ("anna", "Anna Maria Weiß"),
            ("jörg.müller", "Jörg Müller-Lüdenscheidt"),
            ("al", "Al"),
            ("x", "X \"Ace\" O'Neill"),
            ("test", "The Test"),
            ("name", "Account Name"),
            ("serial", "[Serial] (Number)"),
            ("李雷", "李 雷雷"),
            ("a.b-c", "A.  B-C\\D  "),
        ] {
            let p = knowing(state(&[], "", &[], user, full));
            let args: Vec<String> = ["build", "--user", user, "--password-stdin", "--full-name", full, "--jobs", "6"].map(String::from).into();
            let lines = [
                format!("core: anathema-core {}", shown_args(&args)),
                format!("cannot write /Users/{user}/Library: No space left on device (28)"),
                format!("/Users/{user}"),
                format!("the account {user} ({full}) is there"),
                format!("bad name {full:?}, 24.7 GiB"),
            ];
            let shown = lines.iter().map(|l| p.hide(l)).collect::<Vec<_>>().join("\n");
            let bare = shown.replace(ACCOUNT, "");
            let words = |t: &str| t.split(|c: char| !c.is_alphanumeric()).map(String::from).collect::<Vec<_>>();
            for part in std::iter::once(user).chain(full.split_whitespace()).flat_map(words).filter(|w| w.chars().count() >= 2) {
                assert!(!words(&bare).contains(&part), "{user:?} {full:?}: {part:?} in\n{shown}");
            }
            // a name of one letter is hidden where only a name can stand
            assert!(!shown.contains(&format!("Users/{user}")) && !shown.contains(&format!("--user {user}")), "{shown}");
            for kept in ["--password-stdin --full-", " [account name] --jobs 6", "No space left on device (28)", "24.7 GiB", "/Library"] {
                assert!(shown.contains(kept), "{user:?}: {kept:?} missing in\n{shown}");
            }
            assert_eq!(shown.lines().map(|l| p.hide(l)).collect::<Vec<_>>().join("\n"), shown);
        }
    }

    #[test]
    fn a_name_typed_first_and_changed_later_stays_hidden() {
        let mut p = knowing(state(&[], "Home", &[], "bert", "Bert"));
        p.learn(&state(&[], "Office", &[], "carla", ""));
        assert_eq!(p.hide("bert carla Home Office"), "[account name] [account name] [network name] [network name]");
    }

    #[test]
    fn the_header_begins_with_the_mark() {
        // both are in crates/anathema-update/src/oldlog.rs too
        assert!(HEADER.starts_with(MARK) && HEADER.ends_with('\n'));
        assert_eq!(MARK, "# Without names: ");
    }
}
