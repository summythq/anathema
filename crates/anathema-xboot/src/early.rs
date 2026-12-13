//! A flushed ESP journal for the period before ExitBootServices. Pin the last record
//! from the previous boot and alternate the other two files until the next reboot.
use alloc::format;
use alloc::string::String;
use core::fmt::Write;

pub fn sequence(bytes: &[u8]) -> Option<u64> {
    let text = core::str::from_utf8(bytes).ok()?;
    let (body, checksum) = text.strip_suffix('\n')?.rsplit_once("crc32 ")?;
    if checksum.len() != 8
        || crc32fast::hash(body.as_bytes()) != u32::from_str_radix(checksum, 16).ok()?
    {
        return None;
    }
    body.lines()
        .next()?
        .strip_prefix("xboot early v1 save ")?
        .parse()
        .ok()
}

pub struct Journal {
    last: u64,
    slots: [usize; 2],
    history: String,
}

impl Journal {
    pub fn new(files: [&[u8]; 3]) -> Self {
        let (last, pinned) = files
            .iter()
            .enumerate()
            .filter_map(|(i, bytes)| Some((sequence(bytes)?, i)))
            .max()
            .unwrap_or((0, 2));
        Self {
            last,
            slots: [(pinned + 1) % 3, (pinned + 2) % 3],
            history: String::new(),
        }
    }

    pub fn checkpoint(
        &mut self,
        stage: core::fmt::Arguments<'_>,
        save: impl FnOnce(usize, &[u8]) -> bool,
    ) -> bool {
        let Some(next) = self.last.checked_add(1) else {
            return false;
        };
        let _ = writeln!(self.history, "{stage}");
        let mut record = format!("xboot early v1 save {next}\n{}", self.history);
        let crc = crc32fast::hash(record.as_bytes());
        let _ = writeln!(record, "crc32 {crc:08x}");
        if !save(self.slots[0], record.as_bytes()) {
            return false;
        }
        self.last = next;
        self.slots.swap(0, 1);
        true
    }
}
