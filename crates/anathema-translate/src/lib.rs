//! Groundwork for reverse Rosetta (docs/design/reverse-rosetta.md): deciding which files in an
//! app bundle need translating, and keeping track of what has been translated.

pub mod daemon;
pub mod macho;
pub mod manifest;
pub mod scan;
