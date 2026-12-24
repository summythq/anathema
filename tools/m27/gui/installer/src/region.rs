//! Time zone, region and language of the installed macOS: what can be chosen, and the guess that is already made
//! when the page opens. The guess uses only what is on this PC (another system's time zone, the keyboard layout):
//! no server is asked. The engine writes the choice (anathema-rootapply, region.rs; the tables are shared).

const ZONES: &str = include_str!("../../../../../crates/anathema-rootapply/data/zones.tsv");
const COUNTRIES: &str = include_str!("../../../../../crates/anathema-rootapply/data/countries.tsv");
const LANGUAGES: &str = include_str!("../../../../../crates/anathema-rootapply/data/languages.tsv");
const KEYBOARDS: &str = include_str!("../assets/keyboard-regions.tsv");
const ALIASES: &str = include_str!("../assets/zone-aliases.tsv");
const WINDOWS: &str = include_str!("../assets/windows-zones.tsv");

fn rows(table: &'static str) -> impl Iterator<Item = Vec<&'static str>> {
    table.lines().filter(|l| !l.is_empty() && !l.starts_with('#')).map(|l| l.trim_end_matches('\r').split('\t').collect())
}

/// What goes to the engine: "Europe/Berlin", "DE", "de".
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize)]
pub struct RegionChoice {
    pub zone: String,
    pub country: String,
    pub language: String,
}

/// One line of a list to choose from.
#[derive(Clone, Debug)]
pub struct Entry {
    pub id: &'static str,
    pub name: String,
    /// what typing searches besides the name
    pub also: String,
}

pub fn country_name(code: &str) -> &'static str {
    rows(COUNTRIES).find(|r| r[0] == code).map_or("", |r| r[1])
}

pub fn language_name(tag: &str) -> &'static str {
    rows(LANGUAGES).find(|r| r[0] == tag).map_or("", |r| r[1])
}

/// What the region brings with it, in words.
pub fn units_line(code: &str) -> String {
    let row = rows(COUNTRIES).find(|r| r[0] == code);
    let temperature = if row.as_ref().is_some_and(|r| r[2] == "F") { "Fahrenheit" } else { "Celsius" };
    let distance = if row.as_ref().is_some_and(|r| r[3] != "metric") { "miles" } else { "kilometers" };
    format!("Temperature in {temperature}, distances in {distance}.")
}

fn city(zone: &str) -> String {
    zone.rsplit('/').next().unwrap_or(zone).replace('_', " ")
}

/// The country a zone is in; none for "UTC".
pub fn country_of(zone: &str) -> Option<&'static str> {
    rows(ZONES).find(|r| r[0] == zone).map(|r| r[1])
}

/// "New York, United States"
pub fn zone_name(zone: &str) -> String {
    match country_name(country_of(zone).unwrap_or("")) {
        "" => city(zone),
        country => format!("{}, {country}", city(zone)),
    }
}

/// Every time zone, by city.
pub fn zones() -> Vec<Entry> {
    let mut all: Vec<Entry> = rows(ZONES).map(|r| Entry { id: r[0], name: zone_name(r[0]), also: r[0].replace('_', " ") }).collect();
    all.push(Entry { id: "UTC", name: "UTC".into(), also: "GMT universal".into() });
    all.sort_by(|a, b| a.name.cmp(&b.name));
    all
}

pub fn countries() -> Vec<Entry> {
    rows(COUNTRIES).map(|r| Entry { id: r[0], name: r[1].into(), also: r[0].into() }).collect()
}

pub fn languages() -> Vec<Entry> {
    rows(LANGUAGES).map(|r| Entry { id: r[0], name: r[1].into(), also: r[2].into() }).collect()
}

/// Whether what was typed starts a word of the entry ("new york", "york", "germ").
pub fn matches(e: &Entry, typed: &str) -> bool {
    let typed = typed.trim().to_lowercase();
    typed.is_empty()
        || [&e.name, &e.also].iter().any(|s| {
            let s = s.to_lowercase();
            s.char_indices().any(|(i, c)| c.is_alphanumeric() && (i == 0 || !s[..i].chars().next_back().unwrap().is_alphanumeric()) && s[i..].starts_with(&typed))
        })
}

/// The zone another system of this PC uses, as a zone in the list. Linux names it as the list does (or by an older
/// name); Windows has names of its own that stand for several places, of which the keyboard's country picks one.
fn resolve(found: &str, keyboard_country: &str) -> Option<&'static str> {
    if let Some(r) = rows(ZONES).find(|r| r[0] == found) {
        return Some(r[0]);
    }
    if let Some(r) = rows(ALIASES).find(|r| r[0] == found) {
        return Some(r[1]);
    }
    let windows = rows(WINDOWS).find(|r| r[0] == found)?;
    let mut list = windows[1].split(' ');
    let usual = list.clone().next()?;
    Some(list.find(|z| country_of(z) == Some(keyboard_country)).unwrap_or(usual))
}

/// The choice already made when the page opens. `other`: the time zone another system on this PC was set to.
pub fn guess(keyboard: &str, other: Option<&str>) -> RegionChoice {
    let (language, country) = rows(KEYBOARDS).find(|r| r[0] == keyboard).map_or(("en", "US"), |r| (r[1], r[2]));
    // Windows says "UTC" when nobody set it
    let found = other.and_then(|z| resolve(z, country)).filter(|z| *z != "UTC");
    let main = rows(COUNTRIES).find(|r| r[0] == country).map_or("America/New_York", |r| r[4]);
    let zone = found.unwrap_or(main);
    let country = country_of(zone).unwrap_or(country);
    RegionChoice { zone: zone.into(), country: country.into(), language: language.into() }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn g(keyboard: &str, other: Option<&str>) -> (String, String, String) {
        let r = guess(keyboard, other);
        (r.zone, r.country, r.language)
    }

    fn s(a: &str, b: &str, c: &str) -> (String, String, String) {
        (a.into(), b.into(), c.into())
    }

    #[test]
    fn the_keyboard_layout_suggests_all_three() {
        assert_eq!(g("us", None), s("America/New_York", "US", "en"));
        assert_eq!(g("de", None), s("Europe/Berlin", "DE", "de"));
        assert_eq!(g("gb", None), s("Europe/London", "GB", "en"));
        assert_eq!(g("br", None), s("America/Sao_Paulo", "BR", "pt-BR"));
        assert_eq!(g("nobody", None), s("America/New_York", "US", "en"));
    }

    #[test]
    fn another_system_on_the_pc_says_where_it_is() {
        // Linux, and a Linux that still has an older name
        assert_eq!(g("us", Some("Australia/Melbourne")), s("Australia/Melbourne", "AU", "en"));
        assert_eq!(g("us", Some("Asia/Calcutta")), s("Asia/Kolkata", "IN", "en"));
        // Windows: one name for several places
        assert_eq!(g("us", Some("Pacific Standard Time")), s("America/Los_Angeles", "US", "en"));
        assert_eq!(g("nl", Some("W. Europe Standard Time")), s("Europe/Amsterdam", "NL", "nl"));
        assert_eq!(g("us", Some("W. Europe Standard Time")), s("Europe/Berlin", "DE", "en"));
        // nothing useful: the keyboard decides
        assert_eq!(g("fr", Some("UTC")), s("Europe/Paris", "FR", "fr"));
        assert_eq!(g("fr", Some("Mars/Olympus")), s("Europe/Paris", "FR", "fr"));
    }

    #[test]
    fn every_layout_has_a_suggestion_in_the_lists() {
        for l in crate::keymap::layouts() {
            let r = rows(KEYBOARDS).find(|r| r[0] == l.id).unwrap_or_else(|| panic!("{} has no language and country", l.id));
            assert!(!language_name(r[1]).is_empty() && !country_name(r[2]).is_empty(), "{r:?}");
        }
        for r in rows(WINDOWS).chain(rows(ALIASES)) {
            for z in r[1].split(' ') {
                assert!(z == "UTC" || country_of(z).is_some(), "{z}");
            }
        }
    }

    #[test]
    fn the_lists_are_searched_by_any_word() {
        let all = zones();
        let find = |t: &str| all.iter().filter(|e| matches(e, t)).map(|e| e.id).collect::<Vec<_>>();
        assert_eq!(find("new york"), ["America/New_York"]);
        assert!(find("york").contains(&"America/New_York"));
        assert!(find("germany").contains(&"Europe/Berlin"));
        assert!(find("ermany").is_empty());
        assert!(languages().iter().any(|e| matches(e, "deu")));
    }
}
