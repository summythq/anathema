//! Groundwork for arm64 app translation (docs/design/arm64-app-translation.md): deciding which files in an
//! app bundle need translating, and keeping track of what has been translated.

pub mod daemon;
#[cfg(unix)]
pub mod install;
#[cfg(unix)]
pub mod seal;
pub mod macho;
pub mod manifest;
pub mod scan;
