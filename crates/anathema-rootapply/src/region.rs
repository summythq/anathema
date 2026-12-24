//! Region, language and time zone of the installed macOS, stored as a Mac stores what Setup Assistant asks
//! (Setup Assistant never runs here): /etc/localtime, and in the global preferences AppleLocale, AppleLanguages,
//! Country and the units.

use plist::Value;

const ZONES: &str = include_str!("../data/zones.tsv");
const COUNTRIES: &str = include_str!("../data/countries.tsv");
const LANGUAGES: &str = include_str!("../data/languages.tsv");

fn rows(table: &'static str) -> impl Iterator<Item = Vec<&'static str>> {
    table.lines().filter(|l| !l.is_empty() && !l.starts_with('#')).map(|l| l.trim_end_matches('\r').split('\t').collect())
}

/// The country a time zone is in. `None`: not a zone this knows, or one of no country ("UTC").
pub fn country_of(zone: &str) -> Option<&'static str> {
    rows(ZONES).find(|r| r[0] == zone).map(|r| r[1])
}

pub fn is_zone(zone: &str) -> bool {
    zone == "UTC" || country_of(zone).is_some()
}

pub fn is_country(code: &str) -> bool {
    rows(COUNTRIES).any(|r| r[0] == code)
}

pub fn is_language(tag: &str) -> bool {
    rows(LANGUAGES).any(|r| r[0] == tag)
}

/// AppleLocale for a language in a country ("en_DE"), as macOS names it.
pub fn locale(language: &str, country: &str) -> String {
    let base = rows(LANGUAGES).find(|r| r[0] == language).map_or("en", |r| r[2]);
    // Chinese needs its script named where the country doesn't already say it
    let usual: &[&str] = match language {
        "zh-Hans" => &["CN", "SG"],
        "zh-Hant" => &["TW", "HK", "MO"],
        _ => return format!("{base}_{country}"),
    };
    if usual.contains(&country) {
        format!("{base}_{country}")
    } else {
        format!("{}_{country}", language.replace('-', "_"))
    }
}

/// The entry of AppleLanguages ("en-DE", "zh-Hans-CN"). A language that names its country ("pt-BR") stays as it is.
pub fn language_entry(language: &str, country: &str) -> String {
    if language.split('-').skip(1).any(|p| p.len() == 2) {
        language.to_string()
    } else {
        format!("{language}-{country}")
    }
}

/// The keys of /Library/Preferences/.GlobalPreferences.plist for a language in a country.
pub fn preferences(language: &str, country: &str) -> Vec<(&'static str, Value)> {
    let row = rows(COUNTRIES).find(|r| r[0] == country);
    let fahrenheit = row.as_ref().is_some_and(|r| r[2] == "F");
    let units = row.as_ref().map_or("metric", |r| r[3]);
    let text = |s: &str| Value::String(s.to_string());
    let mut out = vec![
        ("AppleLocale", Value::String(locale(language, country))),
        ("AppleLanguages", Value::Array(vec![Value::String(language_entry(language, country))])),
        ("Country", text(country)),
        ("AppleTemperatureUnit", text(if fahrenheit { "Fahrenheit" } else { "Celsius" })),
    ];
    // Britain mixes them (miles on the road, Celsius, grams): the locale alone says that, so nothing is forced
    if units != "uk" {
        out.push(("AppleMetricUnits", Value::Boolean(units == "metric")));
        out.push(("AppleMeasurementUnits", text(if units == "metric" { "Centimeters" } else { "Inches" })));
    }
    out
}

/// What was chosen, completed. Empty or unknown parts are left out: a zone alone (the text installer asks no more)
/// brings its country's units with English.
#[derive(Debug, PartialEq, Eq)]
pub struct Choice {
    pub zone: Option<String>,
    /// language and country
    pub locale: Option<(String, String)>,
}

pub fn choice(zone: &str, country: &str, language: &str) -> Choice {
    let zone = Some(zone).filter(|z| is_zone(z));
    let language = Some(language).filter(|l| is_language(l));
    let country = Some(country).filter(|c| is_country(c)).or_else(|| zone.and_then(country_of));
    let locale = match (language, country) {
        (l, Some(c)) => Some((l.unwrap_or("en").to_string(), c.to_string())),
        // a language without a place: nothing to say which units and formats
        _ => None,
    };
    Choice { zone: zone.map(str::to_string), locale }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn get<'a>(p: &'a [(&str, Value)], k: &str) -> Option<&'a Value> {
        p.iter().find(|(n, _)| *n == k).map(|(_, v)| v)
    }

    #[test]
    fn units_follow_the_country() {
        for (country, temperature, metric) in [("US", "Fahrenheit", Some(false)), ("DE", "Celsius", Some(true)), ("GB", "Celsius", None), ("BS", "Fahrenheit", Some(true)), ("LR", "Celsius", Some(false))] {
            let p = preferences("en", country);
            assert_eq!(get(&p, "AppleTemperatureUnit").and_then(Value::as_string), Some(temperature), "{country}");
            assert_eq!(get(&p, "AppleMetricUnits").and_then(Value::as_boolean), metric, "{country}");
        }
    }

    #[test]
    fn locales_are_named_as_macos_names_them() {
        for (language, country, loc, entry) in [
            ("en", "US", "en_US", "en-US"),
            ("de", "CH", "de_CH", "de-CH"),
            ("en", "DE", "en_DE", "en-DE"),
            ("pt-BR", "BR", "pt_BR", "pt-BR"),
            ("pt-PT", "US", "pt_US", "pt-PT"),
            ("zh-Hans", "CN", "zh_CN", "zh-Hans-CN"),
            ("zh-Hant", "TW", "zh_TW", "zh-Hant-TW"),
            ("zh-Hans", "US", "zh_Hans_US", "zh-Hans-US"),
        ] {
            assert_eq!((locale(language, country), language_entry(language, country)), (loc.to_string(), entry.to_string()));
        }
    }

    #[test]
    fn a_zone_alone_brings_its_country_and_nonsense_is_left_out() {
        assert_eq!(choice("Europe/Berlin", "", ""), Choice { zone: Some("Europe/Berlin".into()), locale: Some(("en".into(), "DE".into())) });
        assert_eq!(choice("../../etc/passwd", "XX", "tlh"), Choice { zone: None, locale: None });
        assert_eq!(choice("UTC", "", "de"), Choice { zone: Some("UTC".into()), locale: None });
        assert_eq!(choice("", "FR", "fr"), Choice { zone: None, locale: Some(("fr".into(), "FR".into())) });
    }

    #[test]
    fn the_tables_agree() {
        for r in rows(COUNTRIES) {
            assert_eq!(r.len(), 5, "{r:?}");
            assert_eq!(country_of(r[4]), Some(r[0]), "the main zone of {} is in it", r[0]);
        }
        for r in rows(ZONES) {
            assert!(is_country(r[1]), "{r:?}");
        }
        assert!(rows(LANGUAGES).all(|r| r.len() == 3));
    }
}
