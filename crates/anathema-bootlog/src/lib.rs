//! Two independent 32 MiB slots in the dedicated boot diagnostic partition.
use std::io::{self, Read, Seek, SeekFrom, Write};

pub const PARTITION_SIZE: u64 = 64 << 20;
const SLOT: u64 = PARTITION_SIZE / 2;
const BLOCK: usize = 4096;
const MAGIC: &[u8] = b"ANATHEMA-BOOTLOG-V1";
pub const MAX_LOG: usize = SLOT as usize - 3 * BLOCK;

pub struct Snapshot {
    pub sequence: u64,
    pub data: Vec<u8>,
}

fn stamp(sequence: u64, data: &[u8]) -> [u8; BLOCK] {
    let mut buf = [0; BLOCK];
    buf[..8].copy_from_slice(&sequence.to_le_bytes());
    buf[8..12].copy_from_slice(&(data.len() as u32).to_le_bytes());
    buf[12..16].copy_from_slice(&crc32fast::hash(data).to_le_bytes());
    buf
}

fn read_slot(
    disk: &mut (impl Read + Seek),
    offset: u64,
    index: u64,
) -> io::Result<Option<Snapshot>> {
    let base = offset + index * SLOT;
    let mut header = [0; BLOCK];
    disk.seek(SeekFrom::Start(base))?;
    disk.read_exact(&mut header)?;
    let mut marker = [0; BLOCK];
    marker[..MAGIC.len()].copy_from_slice(MAGIC);
    if header != marker {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "missing bootlog marker",
        ));
    }
    disk.read_exact(&mut header)?;
    let sequence = u64::from_le_bytes(header[..8].try_into().unwrap());
    let len = u32::from_le_bytes(header[8..12].try_into().unwrap()) as usize;
    if sequence == 0 || (sequence - 1) % 2 != index || !(1..=MAX_LOG).contains(&len) {
        return Ok(None);
    }
    let mut data = vec![0; len.next_multiple_of(BLOCK)];
    disk.read_exact(&mut data)?;
    data.truncate(len);
    let mut footer = [0; BLOCK];
    disk.seek(SeekFrom::Start(base + SLOT - BLOCK as u64))?;
    disk.read_exact(&mut footer)?;
    Ok((header == footer && header == stamp(sequence, &data))
        .then_some(Snapshot { sequence, data }))
}

/// Strict check for the recorder. Never write if either marker or read fails.
pub fn latest(disk: &mut (impl Read + Seek)) -> io::Result<Option<Snapshot>> {
    Ok([read_slot(disk, 0, 0)?, read_slot(disk, 0, 1)?]
        .into_iter()
        .flatten()
        .max_by_key(|s| s.sequence))
}

/// Read-only recovery. A damaged slot cannot authorize a write or invalidate
/// an independently verified save. Do not read unused space on failing media.
pub fn recover_at(
    disk: &mut (impl Read + Seek),
    offset: u64,
    mut warn: impl FnMut(u64, &io::Error),
) -> io::Result<Option<Snapshot>> {
    if offset.checked_add(PARTITION_SIZE).is_none() {
        return Err(io::Error::other("bootlog offset overflow"));
    }
    let mut newest: Option<Snapshot> = None;
    let mut failure = None;
    for index in 0..2 {
        match read_slot(disk, offset, index) {
            Ok(Some(s))
                if newest
                    .as_ref()
                    .is_none_or(|prev| s.sequence > prev.sequence) =>
            {
                newest = Some(s);
            }
            Ok(_) => {}
            Err(e) => {
                warn(index + 1, &e);
                failure = Some(e);
            }
        }
    }
    match (newest, failure) {
        (None, Some(e)) => Err(e),
        (snapshot, _) => Ok(snapshot),
    }
}

/// Write to the older slot. A durable body must precede the commit stamp.
pub fn save<T: Read + Write + Seek>(
    disk: &mut T,
    data: &[u8],
    sync: impl Fn(&mut T) -> io::Result<()>,
) -> io::Result<u64> {
    if data.is_empty() || data.len() > MAX_LOG {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "bad snapshot size",
        ));
    }
    let last = latest(disk)?.map_or(0, |s| s.sequence);
    let next = last
        .checked_add(1)
        .ok_or_else(|| io::Error::other("sequence exhausted"))?;
    let base = (last % 2) * SLOT;
    let header = stamp(next, data);
    disk.seek(SeekFrom::Start(base + BLOCK as u64))?;
    disk.write_all(&header)?;
    let mut body = data.to_vec();
    body.resize(data.len().next_multiple_of(BLOCK), 0);
    disk.write_all(&body)?;
    sync(disk)?;
    disk.seek(SeekFrom::Start(base + SLOT - BLOCK as u64))?;
    disk.write_all(&header)?;
    sync(disk)?;
    Ok(next)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn image() -> Cursor<Vec<u8>> {
        let mut bytes = vec![0; PARTITION_SIZE as usize];
        for slot in bytes.chunks_mut(SLOT as usize) {
            slot[..MAGIC.len()].copy_from_slice(MAGIC);
        }
        Cursor::new(bytes)
    }

    #[test]
    fn interruption_and_corruption_keep_the_previous_save() {
        let mut disk = image();
        assert!(latest(&mut disk).unwrap().is_none());
        for seq in 1..=2 {
            assert_eq!(save(&mut disk, &[seq], |_| Ok(())).unwrap(), seq as u64);
        }
        let cut = save(&mut disk, b"partial", |_| {
            Err(io::Error::other("power loss"))
        });
        assert!(cut.is_err());
        assert_eq!(latest(&mut disk).unwrap().unwrap().data, [2]);
        assert_eq!(save(&mut disk, b"third", |_| Ok(())).unwrap(), 3);
        assert_eq!(latest(&mut disk).unwrap().unwrap().data, b"third");
        disk.get_mut()[2 * BLOCK] ^= 1;
        assert_eq!(latest(&mut disk).unwrap().unwrap().sequence, 2);
    }

    #[test]
    fn wrong_partition_never_gets_a_snapshot() {
        let mut disk = image();
        disk.get_mut()[SLOT as usize] ^= 1;
        assert!(save(&mut disk, b"test", |_| Ok(())).is_err());
        assert_eq!(disk.get_ref()[BLOCK], 0);
    }

    #[test]
    fn damaged_marker_allows_recovery_but_never_a_write() {
        for (bad, good) in [(0, 2), (1, 1)] {
            let mut disk = image();
            save(&mut disk, b"first", |_| Ok(())).unwrap();
            save(&mut disk, b"second", |_| Ok(())).unwrap();
            disk.get_mut()[bad * SLOT as usize] ^= 1;
            let mut warnings = Vec::new();
            let s = recover_at(&mut disk, 0, |n, _| warnings.push(n))
                .unwrap()
                .unwrap();
            assert_eq!(s.sequence, good);
            assert_eq!(warnings, [bad as u64 + 1]);
            assert!(latest(&mut disk).is_err());
            assert!(save(&mut disk, b"refuse", |_| panic!("must not sync")).is_err());
        }
    }

    #[test]
    fn unreadable_first_slot_does_not_block_the_second() {
        struct Fault(Cursor<Vec<u8>>, usize);
        impl Seek for Fault {
            fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
                self.0.seek(pos)
            }
        }
        impl Read for Fault {
            fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                if self.0.position() == 2 * BLOCK as u64 {
                    return Err(io::Error::other("unreadable sector"));
                }
                self.1 += buf.len();
                self.0.read(buf)
            }
        }
        let mut disk = image();
        save(&mut disk, b"first", |_| Ok(())).unwrap();
        save(&mut disk, b"second", |_| Ok(())).unwrap();
        let mut disk = Fault(disk, 0);
        let mut warnings = Vec::new();
        let s = recover_at(&mut disk, 0, |n, _| warnings.push(n))
            .unwrap()
            .unwrap();
        assert_eq!(s.data, b"second");
        assert_eq!(warnings, [1]);
        assert_eq!(disk.1, 6 * BLOCK);
        assert!(recover_at(&mut disk, u64::MAX, |_, _| {}).is_err());
        disk.0.get_mut()[SLOT as usize] ^= 1;
        assert!(recover_at(&mut disk, 0, |_, _| {}).is_err());
    }
}
