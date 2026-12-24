//! Icons at the first login. macOS draws an app's icon the first time an account needs it. On a PC without a graphics card
//! that keeps the processor busy for minutes, and the icons appear one by one. This crate has macOS draw the icons of its
//! own apps once, before anybody logs in (on the installer stick, else at the login window), and gives every account an
//! index that names those pictures, beside what the account has already.
//!
//! It is part of the update helper (`anathema-update-helper icons ...`), the one program of ours that an app update puts
//! into root's folder: systems installed before this existed get it that way.
pub mod ident;
pub mod index;
#[cfg(target_os = "macos")]
pub mod job;
pub mod plan;

/// launchd's description of the job: at boot, when an account is made, and now and then for what a login interrupted.
pub const PLIST: &str = include_str!("../net.summyt.anathema.icons.plist");

/// `run` is launchd's job, `hand-over DIR` is for the installer, `receive` is what `run` starts as an account, `check FILE`
/// reads an index.
pub fn command(args: &[&str]) -> Result<(), Box<dyn std::error::Error>> {
    match args {
        ["check", file] => {
            println!("{} entries", index::read(&std::fs::read(file)?)?.len());
            Ok(())
        }
        #[cfg(target_os = "macos")]
        ["run"] => job::run(),
        #[cfg(target_os = "macos")]
        ["hand-over", to] => job::hand_over(std::path::Path::new(to)),
        #[cfg(target_os = "macos")]
        ["receive"] => job::receive(false),
        #[cfg(target_os = "macos")]
        ["receive", "anew"] => job::receive(true),
        _ => Err("usage: icons run | hand-over DIR | receive | check FILE".into()),
    }
}
