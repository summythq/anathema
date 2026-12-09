//! Read-only NBD client over a unix socket (`qemu-nbd -r -k SOCK image.qcow2`), used to inspect the reference image
//! without mounting it or needing a raw copy. `nbd:SOCK@OFFSET` is accepted wherever an image path is (fsls, extract ...).
//! `SOCK` is a unix socket path, or `tcp:HOST:PORT` (portable; the only form on Windows: `qemu-nbd -r -b 127.0.0.1 -p 10809 image`).
use crate::readat::ReadAt;
use std::io::{self, Read, Write};
use std::net::TcpStream;
#[cfg(unix)]
use std::os::unix::net::UnixStream;
use std::sync::Mutex;

trait Conn: Read + Write + Send {}
impl<T: Read + Write + Send> Conn for T {}

pub struct NbdAt {
    s: Mutex<(Box<dyn Conn>, u64)>,
    base: u64,
    len: u64,
}

impl NbdAt {
    /// `spec` = `SOCKET[@BYTE_OFFSET]` (offset of the APFS partition inside the disk).
    pub fn open(spec: &str) -> io::Result<Self> {
        let (path, base) = match spec.rsplit_once('@') {
            Some((p, o)) => (p, o.parse::<u64>().map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?),
            None => (spec, 0),
        };
        let mut s: Box<dyn Conn> = match path.strip_prefix("tcp:") {
            Some(addr) => Box::new(TcpStream::connect(addr)?),
            #[cfg(unix)]
            None => Box::new(UnixStream::connect(path)?),
            #[cfg(not(unix))]
            None => return Err(io::Error::new(io::ErrorKind::InvalidInput, "on this platform use nbd:tcp:HOST:PORT")),
        };
        let mut b = [0u8; 18];
        s.read_exact(&mut b)?;
        if &b[..16] != b"NBDMAGICIHAVEOPT" {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "not an NBD newstyle server"));
        }
        s.write_all(&1u32.to_be_bytes())?; // client flags: fixed newstyle
        s.write_all(b"IHAVEOPT")?;
        s.write_all(&[0, 0, 0, 1, 0, 0, 0, 0])?; // NBD_OPT_EXPORT_NAME, empty name
        let mut h = [0u8; 10];
        s.read_exact(&mut h)?;
        let size = u64::from_be_bytes(h[..8].try_into().unwrap());
        s.read_exact(&mut [0u8; 124])?;
        Ok(NbdAt { s: Mutex::new((s, 0)), base, len: size.saturating_sub(base) })
    }
}

impl ReadAt for NbdAt {
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
        if offset >= self.len || buf.is_empty() {
            return Ok(0);
        }
        let n = buf.len().min((self.len - offset) as usize).min(32 << 20);
        let mut g = self.s.lock().unwrap();
        g.1 += 1;
        let mut r = Vec::with_capacity(28);
        r.extend_from_slice(&0x25609513u32.to_be_bytes());
        r.extend_from_slice(&[0, 0, 0, 0]); // flags, type READ
        r.extend_from_slice(&g.1.to_be_bytes());
        r.extend_from_slice(&(self.base + offset).to_be_bytes());
        r.extend_from_slice(&(n as u32).to_be_bytes());
        g.0.write_all(&r)?;
        let mut rep = [0u8; 16];
        g.0.read_exact(&mut rep)?;
        if u32::from_be_bytes(rep[..4].try_into().unwrap()) != 0x67446698 || u32::from_be_bytes(rep[4..8].try_into().unwrap()) != 0 {
            return Err(io::Error::new(io::ErrorKind::Other, "NBD read failed"));
        }
        g.0.read_exact(&mut buf[..n])?;
        Ok(n)
    }
    fn len(&self) -> u64 {
        self.len
    }
}
