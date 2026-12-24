//! The optional Mac identity (`\anathema\xidentity`): the model, serial number, board serial, hardware UUID and ROM value
//! of a Mac the person owns, which they entered themselves. Off unless that file exists: the PC keeps its own firmware's
//! data (model Anathema1,1, no serial number, the board's UUID).
//!
//! Nothing here makes a value up, knows which values Apple gives out, or asks a server about one. The check is about
//! form only, so that a cut or damaged file is refused whole and macOS never gets half an identity.
//!
//! macOS gets them the way an Intel Mac's firmware hands them over: `model` and `serial-number` on the device tree root,
//! the UUID as /efi/platform system-id, and MLB and ROM in /chosen, which AnathemaACPIPlatform moves into NVRAM.
//!
//! The values are private: `Debug` hides them, and callers log `note()` only.

use crate::boot_data::crc32;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

/// On the EFI partition, for the update helper (the loader spells it with backslashes).
pub const FILE: &str = "anathema/xidentity";
const HEAD: &str = "anathema-identity 1";
/// A whole file is far smaller. More is not one of ours.
pub const MAX: usize = 1024;

#[derive(Clone, PartialEq, Eq)]
pub struct Identity {
    model: String,
    serial: String,
    board_serial: String,
    uuid: [u8; 16],
    rom: [u8; 6],
}

impl core::fmt::Debug for Identity {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("Identity(hidden)")
    }
}

/// The value that does not have its form.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    Model,
    Serial,
    BoardSerial,
    Uuid,
    Rom,
}

impl Field {
    pub fn key(self) -> &'static str {
        match self {
            Field::Model => "model",
            Field::Serial => "serial",
            Field::BoardSerial => "board-serial",
            Field::Uuid => "uuid",
            Field::Rom => "rom",
        }
    }
}

/// `Name1,2`: letters and digits, a comma, digits.
fn model_form(s: &str) -> bool {
    let Some((name, minor)) = s.split_once(',') else { return false };
    s.len() <= 32
        && name.starts_with(|c: char| c.is_ascii_alphabetic())
        && name.ends_with(|c: char| c.is_ascii_digit())
        && name.bytes().all(|c| c.is_ascii_alphanumeric())
        && !minor.is_empty()
        && minor.bytes().all(|c| c.is_ascii_digit())
}

fn code_form(s: &str, len: core::ops::RangeInclusive<usize>) -> bool {
    len.contains(&s.len()) && s.bytes().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
}

fn hex<const N: usize>(s: &str) -> Option<[u8; N]> {
    if s.len() != 2 * N || !s.bytes().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let mut out = [0u8; N];
    for (i, b) in out.iter_mut().enumerate() {
        *b = u8::from_str_radix(&s[2 * i..2 * i + 2], 16).ok()?;
    }
    // all the same byte is an empty field, not a value
    out.iter().any(|&b| b != out[0]).then_some(out)
}

fn uuid_form(s: &str) -> Option<[u8; 16]> {
    let dashes = s.bytes().enumerate().all(|(i, c)| (c == b'-') == matches!(i, 8 | 13 | 18 | 23));
    (s.len() == 36 && dashes).then(|| hex(&s.replace('-', "")))?
}

impl Identity {
    /// From values as they are written in the file. The first one without its form comes back as the error.
    pub fn new(model: &str, serial: &str, board_serial: &str, uuid: &str, rom: &str) -> Result<Identity, Field> {
        if !model_form(model) {
            return Err(Field::Model);
        }
        if !code_form(serial, 8..=14) {
            return Err(Field::Serial);
        }
        if !code_form(board_serial, 13..=17) {
            return Err(Field::BoardSerial);
        }
        Ok(Identity {
            model: model.into(),
            serial: serial.into(),
            board_serial: board_serial.into(),
            uuid: uuid_form(uuid).ok_or(Field::Uuid)?,
            rom: hex(rom).ok_or(Field::Rom)?,
        })
    }

    /// The file. Its last line is a checksum of everything before it.
    pub fn render(&self) -> String {
        let h = |b: &[u8]| b.iter().map(|x| format!("{x:02X}")).collect::<String>();
        let u = h(&self.uuid);
        let body = format!(
            "{HEAD}\nmodel={}\nserial={}\nboard-serial={}\nuuid={}-{}-{}-{}-{}\nrom={}\n",
            self.model, self.serial, self.board_serial, &u[..8], &u[8..12], &u[12..16], &u[16..20], &u[20..], h(&self.rom)
        );
        format!("{body}check={:08x}\n", crc32(body.as_bytes()))
    }

    /// None unless the file is whole: the exact text `render` writes, with its checksum.
    pub fn parse(file: &[u8]) -> Option<Identity> {
        if file.len() > MAX {
            return None;
        }
        let text = core::str::from_utf8(file).ok()?;
        let mut lines = text.lines();
        if lines.next()? != HEAD {
            return None;
        }
        let mut value = |key: &str| lines.next()?.strip_prefix(key)?.strip_prefix('=');
        let id = Identity::new(value("model")?, value("serial")?, value("board-serial")?, value("uuid")?, value("rom")?).ok()?;
        (id.render() == text).then_some(id)
    }

    /// For the device tree's system-id and platform-uuid, in the byte order of the text.
    pub fn uuid(&self) -> [u8; 16] {
        self.uuid
    }

    /// Properties of the device tree root. `model` replaces the usual one.
    pub fn root_props(&self) -> Vec<(&'static str, Vec<u8>)> {
        let z = |s: &str| [s.as_bytes(), b"\0"].concat();
        alloc::vec![("model", z(&self.model)), ("serial-number", z(&self.serial))]
    }
}

/// What this start did with the file.
#[derive(Debug)]
pub enum State {
    /// no file: the PC's own data
    Off,
    /// the file is there but not whole: the PC's own data too
    Damaged,
    On(Identity),
}

impl State {
    pub fn from_file(file: Option<&[u8]>) -> State {
        match file {
            None => State::Off,
            Some(f) => Identity::parse(f).map_or(State::Damaged, State::On),
        }
    }

    pub fn identity(&self) -> Option<&Identity> {
        match self {
            State::On(id) => Some(id),
            _ => None,
        }
    }

    /// For the start log: never a value.
    pub fn note(&self) -> &'static str {
        match self {
            State::Off => "mac identity: off, the pc's own data",
            State::Damaged => "mac identity: the file is damaged and was not used, the pc's own data",
            State::On(_) => "mac identity: on, as entered in the anathema app (values not logged)",
        }
    }

    /// Properties of /chosen: what the app shows for this start, and with an identity its board serial and ROM.
    pub fn chosen_props(&self) -> Vec<(&'static str, Vec<u8>)> {
        let state = |s: &str| ("anathema-identity", [s.as_bytes(), b"\0"].concat());
        match self {
            State::Off => Vec::new(),
            State::Damaged => alloc::vec![state("damaged")],
            State::On(id) => alloc::vec![
                state("on"),
                ("anathema-mlb", id.board_serial.as_bytes().to_vec()),
                ("anathema-rom", id.rom.to_vec()),
            ],
        }
    }
}
