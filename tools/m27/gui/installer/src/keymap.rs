//! Keyboard layouts: what each key types. The tables come from xkeyboard-config (assets/keymaps/make-keymaps.py)
//! and are compiled in, so the boot image needs neither libxkbcommon nor its data.

use std::collections::HashMap;
use std::sync::OnceLock;

const DATA: &str = include_str!("../assets/keymaps/keymaps.txt");
const ON_MACOS: &str = include_str!("../assets/keymaps/on-macos.txt");
/// added to an accent in a table: a dead key
pub const DEAD: u32 = 0x110000;

pub struct Layout {
    pub id: &'static str,
    pub name: &'static str,
    /// evdev key code -> the character at the levels plain, Shift, AltGr, Shift+AltGr (0: nothing)
    keys: HashMap<u16, [u32; 4]>,
}

impl Layout {
    /// Every key that types something: the evdev code and its four levels.
    pub fn keys(&self) -> impl Iterator<Item = (u16, [u32; 4])> + '_ {
        self.keys.iter().map(|(k, v)| (*k, *v))
    }
}

/// (accent, base letter, the accented letter), for every dead key.
pub fn compositions() -> impl Iterator<Item = (u32, u32, u32)> {
    tables().compose.iter().map(|((a, b), c)| (*a, *b, *c))
}

struct Tables {
    layouts: Vec<Layout>,
    /// (accent, base letter) -> the accented letter
    compose: HashMap<(u32, u32), u32>,
}

fn tables() -> &'static Tables {
    static T: OnceLock<Tables> = OnceLock::new();
    T.get_or_init(|| {
        let mut t = Tables { layouts: vec![], compose: HashMap::new() };
        let hex = |s: &str| u32::from_str_radix(s, 16).unwrap_or(0);
        for line in DATA.lines() {
            if let Some(head) = line.strip_prefix('@') {
                let (id, name) = head.split_once('\t').unwrap_or((head, head));
                t.layouts.push(Layout { id, name, keys: HashMap::new() });
            } else if let Some(d) = line.strip_prefix("D ") {
                let v: Vec<u32> = d.split(' ').map(hex).collect();
                if v.len() == 3 {
                    t.compose.insert((v[0], v[1]), v[2]);
                }
            } else if let (Some(l), Some((code, rest))) = (t.layouts.last_mut(), line.split_once(' ')) {
                let mut lv = [0u32; 4];
                for (i, s) in rest.split(' ').take(4).enumerate() {
                    lv[i] = hex(s);
                }
                if let Ok(c) = code.parse() {
                    l.keys.insert(c, lv);
                }
            }
        }
        t
    })
}

pub fn layouts() -> &'static [Layout] {
    &tables().layouts
}

pub fn find(id: &str) -> Option<&'static Layout> {
    layouts().iter().find(|l| l.id == id)
}

/// Whether every character of `text` is on the same key in macOS, which starts with its own layout for this one.
pub fn same_on_macos(layout: &str, text: &str) -> bool {
    let same = ON_MACOS.lines().find_map(|l| l.split_once('\t').filter(|(id, _)| *id == layout)).map_or("", |(_, chars)| chars);
    text.chars().all(|c| c == ' ' || same.contains(c))
}

/// A short tag for the layout, as printed on a status line ("US", "DE").
pub fn tag(id: &str) -> String {
    id.split(':').next().unwrap_or(id).to_uppercase()
}

#[derive(Clone, Copy, Default, Debug)]
pub struct Mods {
    pub shift: bool,
    pub altgr: bool,
    pub caps: bool,
}

/// Turns key presses into text for one layout, remembering a dead key until the next key.
pub struct Typist {
    layout: &'static Layout,
    dead: Option<u32>,
}

impl Typist {
    pub fn new(id: &str) -> Typist {
        Typist { layout: find(id).or_else(|| find("us")).expect("the US layout is always there"), dead: None }
    }
    pub fn layout(&self) -> &'static Layout {
        self.layout
    }
    pub fn set(&mut self, id: &str) {
        if let Some(l) = find(id) {
            self.layout = l;
            self.dead = None;
        }
    }

    /// The text a key press produces (possibly nothing: a dead key, or a key with no character).
    pub fn press(&mut self, code: u16, m: Mods) -> Option<String> {
        let lv = self.layout.keys.get(&code)?;
        let pick = |shift: bool| lv[(m.altgr as usize) * 2 + shift as usize];
        let mut c = pick(m.shift);
        // Caps Lock turns letters over and leaves the rest alone
        if m.caps && !m.altgr {
            let plain = char::from_u32(lv[0]).filter(|c| c.is_alphabetic());
            if plain.is_some() {
                c = pick(!m.shift);
            }
        }
        if c == 0 && m.altgr {
            c = lv[m.shift as usize];
        }
        if c == 0 {
            return None;
        }
        if c >= DEAD {
            let accent = c - DEAD;
            // the same dead key twice types the accent itself
            if self.dead == Some(accent) {
                self.dead = None;
                return tables().compose.get(&(accent, 0x20)).and_then(|&u| char::from_u32(u)).map(String::from);
            }
            self.dead = Some(accent);
            return None;
        }
        let ch = char::from_u32(c)?;
        match self.dead.take() {
            None => Some(ch.to_string()),
            Some(accent) => match tables().compose.get(&(accent, c)).and_then(|&u| char::from_u32(u)) {
                Some(made) => Some(made.to_string()),
                // no such letter: both come out, as on other systems
                None => {
                    let mut s = tables().compose.get(&(accent, 0x20)).and_then(|&u| char::from_u32(u)).map(String::from).unwrap_or_default();
                    if ch != ' ' {
                        s.push(ch);
                    }
                    Some(s)
                }
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY_Q: u16 = 16;
    const KEY_Y: u16 = 21;
    const KEY_Z: u16 = 44;
    const KEY_A: u16 = 30;
    const KEY_E: u16 = 18;
    const KEY_2: u16 = 3;
    const KEY_EQUAL: u16 = 13;

    #[test]
    fn the_layouts_are_there() {
        assert!(layouts().len() > 60);
        assert_eq!(layouts()[0].id, "us");
        for id in ["us", "gb", "de", "fr", "es", "it", "se", "pl", "br", "us:dvorak", "ch", "tr"] {
            assert!(find(id).is_some(), "{id}");
        }
    }

    #[test]
    fn german_swaps_y_and_z_and_has_altgr() {
        let mut t = Typist::new("de");
        let plain = Mods::default();
        assert_eq!(t.press(KEY_Y, plain).as_deref(), Some("z"));
        assert_eq!(t.press(KEY_Z, plain).as_deref(), Some("y"));
        assert_eq!(t.press(KEY_Q, Mods { altgr: true, ..plain }).as_deref(), Some("@"));
        assert_eq!(t.press(KEY_2, Mods { shift: true, ..plain }).as_deref(), Some("\""));
    }

    #[test]
    fn french_is_azerty_and_caps_lock_only_turns_letters() {
        let mut t = Typist::new("fr");
        assert_eq!(t.press(KEY_Q, Mods::default()).as_deref(), Some("a"));
        assert_eq!(t.press(KEY_A, Mods { caps: true, ..Mods::default() }).as_deref(), Some("Q"));
        assert_eq!(t.press(KEY_A, Mods { caps: true, shift: true, ..Mods::default() }).as_deref(), Some("q"));
        let mut us = Typist::new("us");
        assert_eq!(us.press(KEY_2, Mods { caps: true, ..Mods::default() }).as_deref(), Some("2"));
    }

    #[test]
    fn a_password_is_compared_with_the_keys_of_macos() {
        assert!(same_on_macos("us", "P@ss w0rd! ~`<>\\|"));
        assert!(same_on_macos("de", "lazy Größe 123 a@b{}"));
        assert!(!same_on_macos("de", "a<b"), "beside the left Shift here, left of 1 there");
        assert!(!same_on_macos("de", "é"), "typed with a dead key");
        assert!(same_on_macos("fr", "azerty 42 é") && same_on_macos("cz", "ěšč řžý"));
        assert!(!same_on_macos("hu", "2026"), "0 is left of 1 on a Hungarian keyboard");
        assert!(!same_on_macos("de:neo", "hallo"), "macOS has no such layout");
        assert!(same_on_macos("xx", "") && !same_on_macos("xx", "a"));
        for l in layouts() {
            assert!(ON_MACOS.lines().any(|x| x.split('\t').next() == Some(l.id)), "{}", l.id);
        }
    }

    #[test]
    fn a_dead_key_waits_for_its_letter() {
        let mut t = Typist::new("de");
        assert_eq!(t.press(KEY_EQUAL, Mods::default()), None);
        assert_eq!(t.press(KEY_E, Mods::default()).as_deref(), Some("é"));
        assert_eq!(t.press(KEY_EQUAL, Mods::default()), None);
        assert_eq!(t.press(KEY_EQUAL, Mods::default()).as_deref(), Some("´"));
        assert_eq!(t.press(KEY_EQUAL, Mods::default()), None);
        assert_eq!(t.press(KEY_Q, Mods::default()).as_deref(), Some("´q"));
    }
}
