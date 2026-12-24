//! What a new home looks like on macOS 27.3: folders and modes as `createhomedir` and the first login leave them. The
//! installers and the one-time repair of an existing home (anathema-update) take them from here.

/// A folder below the home, the mode of a new one, and whether it holds an empty `.localized` (the Finder then shows its
/// name in the user's language). Parents come before their children.
pub struct Folder {
    pub path: &'static str,
    pub mode: u32,
    pub localized: bool,
}

const fn f(path: &'static str, mode: u32, localized: bool) -> Folder {
    Folder { path, mode, localized }
}

/// The home itself. Every account is in the group staff, so others can enter it, but only reach what is open below:
/// Public, and nothing else.
pub const HOME_MODE: u32 = 0o750;
pub const HOME_FOLDERS: &[Folder] = &[
    f("Desktop", 0o700, true),
    f("Documents", 0o700, true),
    f("Downloads", 0o700, true),
    f("Library", 0o700, true),
    f("Library/Application Support", 0o755, false),
    f("Library/Caches", 0o700, false),
    f("Library/Compositions", 0o700, true),
    f("Library/Containers", 0o700, false),
    f("Library/Daemon Containers", 0o700, false),
    f("Library/Favorites", 0o700, true),
    f("Library/Group Containers", 0o700, false),
    f("Library/Input Methods", 0o700, true),
    f("Library/Preferences", 0o700, false),
    f("Movies", 0o700, true),
    f("Music", 0o700, true),
    f("Pictures", 0o700, true),
    f("Public", 0o755, true),
    f("Public/Drop Box", 0o733, true),
];
