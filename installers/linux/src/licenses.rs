//! The text of the Licenses dialog: Anathema's own licence, the repo's notices, those of the code in this app and in the
//! `anathema-flash` program that ships beside it, and the licences of the fonts that ship inside it
//! (fonts.rs).

const LICENSE: &str = include_str!("../../../LICENSE");
const REPO_NOTICES: &str = include_str!("../../../THIRD_PARTY.md");
const APP_NOTICES: &str = include_str!("../THIRD_PARTY.md");
const FONT_LICENSES: [&str; 3] = [
    include_str!("../fonts/OFL-eb-garamond.txt"),
    include_str!("../fonts/OFL-martian-mono.txt"),
    include_str!("../fonts/OFL-pixelify-sans.txt"),
];

/// The list is too long for the dialog: package.sh puts it beside the app.
const CRATES: &str = "The Rust packages in this app and in anathema-flash are listed with their licenses in LICENSES/THIRD_PARTY_CRATES.txt, in the folder this app came in.";

pub fn text() -> String {
    // THIRD_PARTY.md opens with the same words as the heading above it
    let notices = REPO_NOTICES.trim().trim_start_matches("# Third-party code").trim();
    let notices = format!("{notices}\n\n{}", APP_NOTICES.trim().trim_start_matches("# Third-party code").trim());
    let fonts = FONT_LICENSES.map(|f| f.replace("\r\n", "\n").trim().to_string()).join("\n\n");
    format!("Anathema\n\n{}\n\n\nThird-party code\n\n{CRATES}\n\n{notices}\n\n\nFonts\n\n{fonts}\n", LICENSE.trim())
}

#[cfg(test)]
mod tests {
    #[test]
    fn every_required_notice_is_there_under_its_heading() {
        let t = super::text();
        assert!(t.starts_with("Anathema\n\nMIT License") && t.contains("Anathema contributors"));
        assert!(t.contains("Intel Corp") && t.contains("ed25519-dalek") && t.contains("curve25519-dalek"));
        assert!(t.contains("LICENSES/THIRD_PARTY_CRATES.txt"));
        let at = |s: &str| t.find(s).unwrap_or_else(|| panic!("{s:?} is missing"));
        assert!(at("\nThird-party code\n\n") < at("\nFonts\n\n"));
        assert!(at("\nFonts\n\n") < at("SIL OPEN FONT LICENSE"));
    }
}
