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

fn read_slot(disk: &mut (impl Read + Seek), index: u64) -> io::Result<Option<Snapshot>> {
    let base = index * SLOT;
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

pub fn latest(disk: &mut (impl Read + Seek)) -> io::Result<Option<Snapshot>> {
    Ok([read_slot(disk, 0)?, read_slot(disk, 1)?]
        .into_iter()
        .flatten()
        .max_by_key(|s| s.sequence))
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
}
