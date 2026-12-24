//! What the helper takes out of a log before anyone but root can read it: the rules of the app's
//! `apps/companion/Sources/AnathemaCompanion/Scrubber.swift`, which cleans once more. Change both together. Their tests
//! read the same made-up lines (`tests/fixtures/private.json`).

use fancy_regex::{Captures, Regex};
use std::path::Path;

/// The values this PC knows about itself. Patterns catch the rest.
#[derive(Default)]
pub struct Known {
    pub users: Vec<String>,
    pub computers: Vec<String>,
    /// Serial numbers of this PC and its drives, for the places where a log names one without saying what it is.
    pub serials: Vec<String>,
}

const HARMLESS: [&str; 19] = [
    "anathema", "root", "admin", "administrator", "user", "guest", "shared", "apple", "mac", "macbook", "macos", "imac",
    "pro", "mini", "the", "pc", "local", "wheel", "staff",
];

fn harmless(word: &str) -> bool {
    HARMLESS.contains(&word.to_lowercase().as_str())
}

/// What ends a path. Spaces do not: folder names have them.
const PATH_END: &str = r#"[^"'\n\r<>|,;:()\[\]{}]"#;

fn paths() -> Vec<(String, &'static str)> {
    let p = |head: &str, tail: &str| format!("{head}{PATH_END}{tail}");
    vec![
        (p(r"(?i)(?:/System/Volumes/Data)?/(?:Users|home)/(?!Shared\b)", "+"), "[home path]"),
        (p(r"(?i)[A-Z]:\\+Users\\+", "+"), "[home path]"),
        (p(r"(?<![\w.])~[\w.-]*/", "*"), "[home path]"),
        (p(r"/Volumes/(?!\[)", "+"), "/Volumes/[drive]"),
        (p(r"(?:/private)?/var/folders/", "+"), "[temporary folder]"),
        (r"[\p{L}\p{N}._%+-]+@[\p{L}\p{N}-]+(?:\.[\p{L}\p{N}-]+)+".into(), "[email]"),
    ]
}

const PATTERNS: &[(&str, &str)] = &[
    (r#"(?i)("(?:b?ssid(?:_str)?|IO80211SSID)"\s*[:=]\s*)"[^"\n]*""#, "${1}\"[network name]\""),
    (r#"(?i)\b(b?ssid)(\s*[=:]\s*|\s+)(?![\["])[^\n,]+"#, "${1}${2}[network name]"),
    (r#"(?i)((?:serial[ _-]?(?:number|num|no\b\.?)?(?:[ _-]?string)?|\bS/N)["']?\s*[:=]\s*["']?)(?!\[)[\p{L}\p{N}._-]{4,}"#, "${1}[serial number]"),
    (r"(?i)(\bserial(?:[ _-]?number)?\s+)(?=[\p{L}._-]*\p{N})[\p{L}\p{N}._-]{6,}", "${1}[serial number]"),
    (r"(?i)\b(wwn-0x|wwn\.|eui\.|naa\.)[0-9a-f]{8,}", "${1}[serial number]"),
    (r#"(?i)((?:crashReporterKey|anonymous uuid|incident identifier|incident_id|incident)["']?\s*[:=]\s*["']?)[0-9a-f-]{16,}"#, "${1}[id]"),
    (r"(?i)(?<![0-9a-f])[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}(?![0-9a-f])", "[id]"),
    (r#"(?i)((?<![\p{L}\p{N}])(?:MLB|ROM|BoardSerialNumber|board[ _-]?serial(?:[ _-]?number)?|mlb[ _-]serial(?:[ _-]number)?|SystemSerialNumber|SystemUUID|(?:IOPlatform|hardware )UUID)["']?\s*[=:]\s*["'<]?)(?!\[)(?=[^\s"'<>,;]*\p{N})[\p{L}\p{N}%+/=:-]{6,}"#, "${1}[serial number]"),
    (r"(?i)((?<![\p{L}\p{N}])(?:MLB|board serial)\s+)(?=[A-Z]*\p{N})[A-Z0-9]{10,}", "${1}[serial number]"),
    (r#"(?i)((?<![\p{L}\p{N}])ROM["']?\s*[=:]?\s*<)[0-9a-f ]{12,}(>)"#, "${1}[serial number]${2}"),
    (r#"(?i)((?<![\p{L}\p{N}])ROM["']?\s*[=:]\s*["'<]?)(?:[0-9a-f]{2}[:-]?){5}[0-9a-f]{2}(?![0-9a-f])"#, "${1}[serial number]"),
    (r"(?i)(?<![0-9a-f:-])[0-9a-f]{2}([:-])(?:[0-9a-f]{2}\1){4}[0-9a-f]{2}(?![0-9a-f]|\1[0-9a-f])", "[hardware address]"),
    (r"(?i)\b(en|wl|ww)x[0-9a-f]{12}\b", "${1}x[hardware address]"),
    (r#"(?i)((?:IOMACAddress|MAC ?Address|hwaddr|bssid)["']?\s*[:=]?\s*<?)[0-9a-f]{12}\b"#, "${1}[hardware address]"),
    (r"(?<![\d.])(?:(?:25[0-5]|2[0-4]\d|1?\d?\d)\.){3}(?:25[0-5]|2[0-4]\d|1?\d?\d)(?!\.?\d)", "[network address]"),
    (r#"(?i)\b((?:user ?name|full ?name|account name|computer ?name|host ?name|logname|USER)["']?\s*[:=]\s*["']?)(?![\["'])[^"'\n,;]+"#, "${1}[name]"),
    (r"(?i)(?<![\p{L}\p{N}.\]-])[\p{L}\p{N}][\p{L}\p{N}'’-]*\.(?:local|lan|home)(?![\p{L}\p{N}.-])", "[computer name]"),
];

fn regex(pattern: &str) -> Result<Regex, String> {
    Regex::new(pattern).map_err(|e| e.to_string())
}

/// Replaces every match. An engine that gives up is an error, so that nothing half cleaned gets out.
fn replace(text: &str, re: &Regex, with: impl Fn(&Captures) -> String) -> Result<String, String> {
    let mut out = String::new();
    let mut end = 0;
    for found in re.captures_iter(text) {
        let c = found.map_err(|e| e.to_string())?;
        let Some(m) = c.get(0) else { continue };
        out.push_str(&text[end..m.start()]);
        out.push_str(&with(&c));
        end = m.end();
    }
    out.push_str(&text[end..]);
    Ok(out)
}

fn expand(text: &str, re: &Regex, with: &str) -> Result<String, String> {
    replace(text, re, |c| {
        let mut out = String::new();
        c.expand(with, &mut out);
        out
    })
}

fn literal(word: &str) -> Result<Regex, String> {
    regex(&format!("(?i){}", fancy_regex::escape(word)))
}

/// The rules, compiled once for a whole log. Each line is cleaned by itself: every rule is about one line, and the
/// engine gives up on very long texts.
pub struct Cleaner {
    before: Vec<(Regex, &'static str)>,
    talks: Regex,
    double: Regex,
    single: Regex,
    patterns: Vec<(Regex, &'static str)>,
    ipv6: Regex,
    names: Vec<Regex>,
}

impl Cleaner {
    pub fn new(known: &Known) -> Result<Cleaner, String> {
        let mut before = Vec::new();
        let longest_first = |list: &[String], least: usize| {
            let mut v: Vec<String> = list.iter().filter(|w| w.chars().count() >= least && !harmless(w)).cloned().collect();
            v.sort_by_key(|w| (std::cmp::Reverse(w.len()), w.clone()));
            v.dedup();
            v
        };
        for serial in longest_first(&known.serials, 4) {
            before.push((literal(&serial)?, "[serial number]"));
        }
        for computer in longest_first(&known.computers, 3) {
            before.push((literal(&computer)?, "[computer name]"));
        }
        for (pattern, with) in paths() {
            before.push((regex(&pattern)?, with));
        }
        let mut patterns = Vec::new();
        for (pattern, with) in PATTERNS {
            patterns.push((regex(pattern)?, *with));
        }
        // whole words only, and two letter names must match the case too
        let words: Vec<String> = known
            .users
            .iter()
            .flat_map(|u| std::iter::once(u.trim()).chain(u.split([' ', '.'])))
            .map(String::from)
            .collect();
        let mut names = Vec::new();
        for w in longest_first(&words, 2) {
            let flags = if w.chars().count() >= 3 { "(?i)" } else { "" };
            names.push(regex(&format!(
                r"{flags}(?<![\p{{L}}\p{{N}}\[]){}(?![\p{{L}}\p{{N}}])",
                fancy_regex::escape(&w)
            ))?);
        }
        Ok(Cleaner {
            before,
            talks: regex(r"(?i)wi-?fi\b|wlan\d|wlp\d|ssid|airport\b|hotspot|\bjoin(?:ing|ed)?\b|is no longer in range")?,
            double: regex(r#""(?!\[)[^"\n]*""#)?,
            single: regex(r"(?<![\p{L}])'(?!\[)[^'\n]*'(?![\p{L}])")?,
            patterns,
            ipv6: regex(r"(?<![\p{L}\p{N}_:.])[0-9a-fA-F]{0,4}(?::[0-9a-fA-F]{0,4}){2,7}(?:%[a-z0-9]+)?(?![\p{L}\p{N}_:])")?,
            names,
        })
    }

    fn line(&self, line: &str) -> Result<String, String> {
        let mut s = line.replace("\\/", "/");
        for (re, with) in &self.before {
            s = expand(&s, re, with)?;
        }
        // lines about Wi-Fi name the network in quotes
        let json = matches!(s.trim_start().chars().next(), Some('"' | '{'));
        if !json && self.talks.is_match(&s).map_err(|e| e.to_string())? {
            s = expand(&s, &self.double, "\"[network name]\"")?;
            s = expand(&s, &self.single, "'[network name]'")?;
        }
        for (re, with) in &self.patterns {
            s = expand(&s, re, with)?;
        }
        // eight groups, or a "::" with a digit somewhere: a time and a C++ name are neither
        s = replace(&s, &self.ipv6, |c| {
            let t = c.get(0).map_or("", |m| m.as_str());
            let groups: Vec<&str> = t.split('%').next().unwrap_or("").split(':').collect();
            let full = groups.len() == 8 && groups.iter().all(|g| !g.is_empty());
            let short = t.contains("::") && t.chars().any(|c| c.is_ascii_digit());
            if full || short { "[network address]".into() } else { t.into() }
        })?;
        for re in &self.names {
            s = expand(&s, re, "[name]")?;
        }
        Ok(s)
    }

    /// A line the engine can't finish is left out: it must not get out as it is.
    pub fn clean(&self, text: &str) -> String {
        let lines: Vec<String> = text.split('\n').map(|l| self.line(l).unwrap_or_else(|_| "[line left out]".into())).collect();
        lines.join("\n")
    }
}

/// The serial numbers in what `ioreg -l` prints.
pub fn ioreg_serials(listing: &str) -> Vec<String> {
    const KEYS: [&str; 5] = ["IOPlatformSerialNumber", "IOPlatformUUID", "Serial Number", "USB Serial Number", "kUSBSerialNumberString"];
    listing
        .lines()
        .filter_map(|l| {
            let (key, value) = l.split_once("\" = \"")?;
            let key = key.rsplit('"').next()?;
            KEYS.contains(&key).then(|| value.trim_end().trim_end_matches('"').trim().to_string())
        })
        .filter(|v| v.len() >= 4)
        .collect()
}

/// Read from this Mac's I/O Registry.
pub fn system_serials() -> Vec<String> {
    #[cfg(target_os = "macos")]
    if let Ok(out) = std::process::Command::new("/usr/sbin/ioreg").args(["-l", "-w0"]).output() {
        return ioreg_serials(&String::from_utf8_lossy(&out.stdout));
    }
    Vec::new()
}

/// Account and computer names, read as root. `root` is "/" except in tests.
pub fn known(root: &Path) -> Known {
    let mut k = Known::default();
    let dirs = |p: &str| std::fs::read_dir(root.join(p)).into_iter().flatten().flatten();
    for e in dirs("Users") {
        let name = e.file_name().to_string_lossy().into_owned();
        if !name.starts_with('.') {
            k.users.push(name);
        }
    }
    // the full names, which only root can read
    for e in dirs("private/var/db/dslocal/nodes/Default/users") {
        let name = e.file_name().to_string_lossy().into_owned();
        if name.starts_with('_') {
            continue;
        }
        let Ok(v) = plist::Value::from_file(e.path()) else { continue };
        for key in ["name", "realname"] {
            let values = v.as_dictionary().and_then(|d| d.get(key)).and_then(|a| a.as_array());
            k.users.extend(values.into_iter().flatten().filter_map(|x| x.as_string().map(String::from)));
        }
    }
    if let Ok(v) = plist::Value::from_file(root.join("Library/Preferences/SystemConfiguration/preferences.plist")) {
        let system = v.as_dictionary().and_then(|d| d.get("System")).and_then(|x| x.as_dictionary());
        let at = |a: &str, b: &str| system.and_then(|s| s.get(a)).and_then(|x| x.as_dictionary()).and_then(|d| d.get(b));
        let host = system.and_then(|s| s.get("Network")).and_then(|x| x.as_dictionary()).and_then(|d| d.get("HostNames"));
        let local = host.and_then(|x| x.as_dictionary()).and_then(|d| d.get("LocalHostName"));
        for name in [at("System", "ComputerName"), at("System", "HostName"), local].into_iter().flatten() {
            if let Some(n) = name.as_string() {
                k.computers.push(n.to_string());
                k.computers.push(n.replace('\u{2019}', "'"));
            }
        }
    }
    k
}
