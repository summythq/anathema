//! The text of the Licenses dialog, built into the program: Anathema's own licence, what `anathema-core licenses`
//! prints, and the licences of the fonts that ship inside it (fonts.rs).

const LICENSE: &str = include_str!("../../../LICENSE");
const FONT_LICENSES: [&str; 3] = [
    include_str!("../fonts/OFL-eb-garamond.txt"),
    include_str!("../fonts/OFL-martian-mono.txt"),
    include_str!("../fonts/OFL-pixelify-sans.txt"),
];

pub fn text() -> String {
    let notices = anathema_core::third_party_notices();
    // THIRD_PARTY.md opens with the same words as the heading above it
    let notices = notices.trim().trim_start_matches("# Third-party code").trim();
    let fonts = FONT_LICENSES.map(|f| f.replace("\r\n", "\n").trim().to_string()).join("\n\n");
    format!("Anathema\n\n{}\n\n\nThird-party code\n\n{notices}\n\n\nFonts\n\n{fonts}\n", LICENSE.trim())
}

#[cfg(test)]
mod tests {
    #[test]
    fn every_required_notice_is_there_under_its_heading() {
        let t = super::text();
        assert!(t.starts_with("Anathema\n\nMIT License") && t.contains("Anathema contributors"));
        assert!(t.contains("Copyright (c) 2015-2016, Apple Inc.") && t.contains("Intel Corp"));
        let at = |s: &str| t.find(s).unwrap_or_else(|| panic!("{s:?} is missing"));
        assert!(at("\nThird-party code\n\n") < at("\nFonts\n\n"));
        assert!(at("\nFonts\n\n") < at("SIL OPEN FONT LICENSE"));
    }
}
