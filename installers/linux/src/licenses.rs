//! The text of the Licenses dialog: Anathema's own licence, what the shipped `anathema-core licenses` prints (the
//! repo's notices when there is no core), this app's own notices, and the licences of the fonts that ship inside it
//! (fonts.rs).

const LICENSE: &str = include_str!("../../../LICENSE");
const REPO_NOTICES: &str = include_str!("../../../THIRD_PARTY.md");
const APP_NOTICES: &str = include_str!("../THIRD_PARTY.md");
const FONT_LICENSES: [&str; 3] = [
    include_str!("../fonts/OFL-eb-garamond.txt"),
    include_str!("../fonts/OFL-martian-mono.txt"),
    include_str!("../fonts/OFL-pixelify-sans.txt"),
];

pub fn text() -> String {
    let notices = core_notices().unwrap_or_else(|| REPO_NOTICES.into());
    // THIRD_PARTY.md opens with the same words as the heading above it
    let notices = notices.trim().trim_start_matches("# Third-party code").trim();
    let notices = format!("{notices}\n\n{}", APP_NOTICES.trim().trim_start_matches("# Third-party code").trim());
    let fonts = FONT_LICENSES.map(|f| f.replace("\r\n", "\n").trim().to_string()).join("\n\n");
    format!("Anathema\n\n{}\n\n\nThird-party code\n\n{notices}\n\n\nFonts\n\n{fonts}\n", LICENSE.trim())
}

/// The notices of the core in this app. The command line ends every run with a "done" event, which is not part of them.
fn core_notices() -> Option<String> {
    let out = std::process::Command::new(crate::backend::core_binary()).arg("licenses").output().ok().filter(|o| o.status.success())?;
    let text = String::from_utf8(out.stdout).ok()?;
    let text = text.lines().filter(|l| *l != r#"{"event":"done"}"#).collect::<Vec<_>>().join("\n");
    (!text.trim().is_empty()).then_some(text)
}

#[cfg(test)]
mod tests {
    #[test]
    fn every_required_notice_is_there_under_its_heading() {
        let t = super::text();
        assert!(t.starts_with("Anathema\n\nMIT License") && t.contains("Anathema contributors"));
        assert!(t.contains("Intel Corp") && t.contains("ed25519-dalek") && t.contains("curve25519-dalek"));
        let at = |s: &str| t.find(s).unwrap_or_else(|| panic!("{s:?} is missing"));
        assert!(at("\nThird-party code\n\n") < at("\nFonts\n\n"));
        assert!(at("\nFonts\n\n") < at("SIL OPEN FONT LICENSE"));
    }

    #[test]
    #[ignore = "needs anathema-core's own notices: crates/anathema-core is not in this tree"]
    fn the_core_notices_carry_the_lzvn_licence() {
        // only a core that has the LZVN port owes the notice
        if !std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../../crates/anathema-media/src/lzvn_enc.rs")).exists() {
            return;
        }
        assert!(super::text().contains("Copyright (c) 2015-2016, Apple Inc."));
    }
}
