//! `obj_phys_t` helpers and little-endian field access (Apple File System Reference, "Objects").

use crate::apfs_write::fletcher64;

pub fn r16(b: &[u8], o: usize) -> u16 {
    u16::from_le_bytes(b[o..o + 2].try_into().unwrap())
}
pub fn r32(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes(b[o..o + 4].try_into().unwrap())
}
pub fn r64(b: &[u8], o: usize) -> u64 {
    u64::from_le_bytes(b[o..o + 8].try_into().unwrap())
}
pub fn w16(b: &mut [u8], o: usize, v: u16) {
    b[o..o + 2].copy_from_slice(&v.to_le_bytes());
}
pub fn w32(b: &mut [u8], o: usize, v: u32) {
    b[o..o + 4].copy_from_slice(&v.to_le_bytes());
}
pub fn w64(b: &mut [u8], o: usize, v: u64) {
    b[o..o + 8].copy_from_slice(&v.to_le_bytes());
}

/// Fletcher-64 of bytes 8.. matches the stored checksum.
pub fn cksum_ok(b: &[u8]) -> bool {
    b.len() >= 32 && fletcher64(b) == r64(b, 0) && r64(b, 0) != 0
}

/// Set the header fields and the checksum; must be the last change to the object.
pub fn seal(b: &mut [u8], oid: u64, xid: u64, otype: u32, subtype: u32) {
    w64(b, 8, oid);
    w64(b, 16, xid);
    w32(b, 24, otype);
    w32(b, 28, subtype);
    reseal(b);
}

/// New checksum after an in-place change.
pub fn reseal(b: &mut [u8]) {
    let c = fletcher64(b);
    w64(b, 0, c);
}

pub fn oid(b: &[u8]) -> u64 {
    r64(b, 8)
}
pub fn xid(b: &[u8]) -> u64 {
    r64(b, 16)
}
pub fn otype(b: &[u8]) -> u32 {
    r32(b, 24)
}
pub fn subtype(b: &[u8]) -> u32 {
    r32(b, 28)
}

pub const OBJECT_TYPE_NX_SUPERBLOCK: u32 = 1;
pub const OBJECT_TYPE_SPACEMAN: u32 = 5;
pub const OBJECT_TYPE_SPACEMAN_CIB: u32 = 7;
pub const OBJECT_TYPE_OMAP: u32 = 0xB;
pub const OBJECT_TYPE_CHECKPOINT_MAP: u32 = 0xC;
pub const OBJECT_TYPE_FS: u32 = 0xD;
pub const OBJECT_TYPE_FSTREE: u32 = 0xE;
pub const OBJECT_TYPE_BLOCKREFTREE: u32 = 0xF;
