//! pbzx: Apple's chunked xz container (and its OS 27 variant pbzm, whose chunks are LZRAVEN). After the magic and a u64 chunk size, each chunk is
//! `[u64 BE uncompressed size][u64 BE stored size][data]`; data is stored as is when the two
//! sizes match, otherwise it is a complete xz stream. Chunks are independent, so they are
//! decoded on worker threads and handed back in order.

use anyhow::{anyhow, bail, Result};
use std::collections::BTreeMap;
use std::io::{self, Read};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{channel, sync_channel, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;

const XZ_MAGIC: &[u8] = &[0xfd, b'7', b'z', b'X', b'Z', 0];
const LZRAVEN_MAGIC: &[u8] = &[0x2B, 0x00, 0xCA, 0xEC];

type Decoded = (u64, std::result::Result<Vec<u8>, String>);

/// Chunks read but not yet handed to the consumer are capped, so a slow consumer (a slow disk
/// behind it) never makes the decoded data pile up in memory.
struct Window {
    state: Mutex<(usize, bool)>, // (in flight, closed)
    room: Condvar,
    cap: usize,
}

impl Window {
    /// Waits for room for one more chunk; false once the consumer is gone.
    fn take(&self) -> bool {
        let Ok(mut st) = self.state.lock() else { return false };
        while st.0 >= self.cap && !st.1 {
            st = match self.room.wait(st) {
                Ok(s) => s,
                Err(_) => return false,
            };
        }
        if st.1 {
            return false;
        }
        st.0 += 1;
        true
    }
    fn give(&self) {
        if let Ok(mut st) = self.state.lock() {
            st.0 = st.0.saturating_sub(1);
        }
        self.room.notify_one();
    }
    fn close(&self) {
        if let Ok(mut st) = self.state.lock() {
            st.1 = true;
        }
        self.room.notify_all();
    }
}

pub struct Pbzx {
    results: Receiver<Decoded>,
    pending: BTreeMap<u64, std::result::Result<Vec<u8>, String>>,
    next: u64,
    buf: Vec<u8>,
    pos: usize,
    consumed: Arc<AtomicU64>,
    done: bool,
    window: Arc<Window>,
}

fn decode(usize_: u64, data: Vec<u8>) -> std::result::Result<Vec<u8>, String> {
    if data.len() as u64 == usize_ {
        return Ok(data);
    }
    if data.starts_with(LZRAVEN_MAGIC) {
        return crate::lzraven::decode(&data, usize_ as usize).map_err(|e| format!("pbzm chunk: {e}"));
    }
    if !data.starts_with(XZ_MAGIC) {
        return Err("pbzx chunk is neither stored, xz nor lzraven".into());
    }
    let mut out = Vec::with_capacity(usize_ as usize);
    lzma_rs::xz_decompress(&mut &data[..], &mut out).map_err(|e| format!("pbzx xz chunk: {e}"))?;
    if out.len() as u64 != usize_ {
        return Err(format!("pbzx chunk decoded to {} bytes, header says {usize_}", out.len()));
    }
    Ok(out)
}

type Decoder = fn(u64, Vec<u8>) -> std::result::Result<Vec<u8>, String>;

/// A decoder that panics is an error of its chunk. Its thread gone without a word would leave the reader waiting for
/// room and the consumer for the chunk, or end the stream as if it were whole when it was the last one.
fn guarded(decode: Decoder, usize_: u64, data: Vec<u8>) -> std::result::Result<Vec<u8>, String> {
    std::panic::catch_unwind(move || decode(usize_, data)).unwrap_or_else(|_| Err("pbzx chunk: the decoder crashed".into()))
}

/// Reads chunks in order and queues them for the workers. Errors are reported in sequence.
fn read_chunks<R: Read>(mut inner: R, jobs: std::sync::mpsc::SyncSender<(u64, u64, Vec<u8>)>, results: Sender<Decoded>, consumed: Arc<AtomicU64>, window: Arc<Window>) {
    let mut seq = 0u64;
    loop {
        if !window.take() {
            return;
        }
        let mut hdr = [0u8; 16];
        let mut got = 0;
        while got < 16 {
            match inner.read(&mut hdr[got..]) {
                Ok(0) => break,
                Ok(n) => got += n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => {
                    let _ = results.send((seq, Err(format!("pbzx read: {e}"))));
                    return;
                }
            }
        }
        if got == 0 {
            return;
        }
        if got < 16 {
            let _ = results.send((seq, Err("pbzx chunk header truncated".into())));
            return;
        }
        let usize_ = u64::from_be_bytes(hdr[..8].try_into().unwrap());
        let csize = u64::from_be_bytes(hdr[8..].try_into().unwrap());
        if csize > 1 << 30 || usize_ > 1 << 30 {
            let _ = results.send((seq, Err(format!("pbzx chunk sizes {usize_}/{csize} are implausible"))));
            return;
        }
        let mut data = vec![0u8; csize as usize];
        if let Err(e) = inner.read_exact(&mut data) {
            let _ = results.send((seq, Err(format!("pbzx chunk truncated: {e}"))));
            return;
        }
        consumed.fetch_add(16 + csize, Ordering::Relaxed);
        if jobs.send((seq, usize_, data)).is_err() {
            return;
        }
        seq += 1;
    }
}

impl Pbzx {
    pub fn new<R: Read + Send + 'static>(inner: R, threads: usize) -> Result<Pbzx> {
        Pbzx::with(inner, threads, decode)
    }

    fn with<R: Read + Send + 'static>(mut inner: R, threads: usize, decode: Decoder) -> Result<Pbzx> {
        let mut head = [0u8; 12];
        inner.read_exact(&mut head).map_err(|e| anyhow!("pbzx header: {e}"))?;
        if &head[..4] != b"pbzx" && &head[..4] != b"pbzm" {
            bail!("not a pbzx/pbzm stream");
        }
        let consumed = Arc::new(AtomicU64::new(12));
        let threads = threads.max(1);
        let (job_tx, job_rx) = sync_channel::<(u64, u64, Vec<u8>)>(threads * 2);
        let (res_tx, res_rx) = channel::<Decoded>();
        let job_rx = Arc::new(Mutex::new(job_rx));
        for _ in 0..threads {
            let job_rx = job_rx.clone();
            let res_tx = res_tx.clone();
            thread::spawn(move || loop {
                let job = job_rx.lock().map(|rx| rx.recv());
                let Ok(Ok((seq, usize_, data))) = job else { return };
                if res_tx.send((seq, guarded(decode, usize_, data))).is_err() {
                    return;
                }
            });
        }
        let c = consumed.clone();
        let window = Arc::new(Window { state: Mutex::new((0, false)), room: Condvar::new(), cap: threads * 2 });
        let w = window.clone();
        thread::spawn(move || read_chunks(inner, job_tx, res_tx, c, w));
        Ok(Pbzx { results: res_rx, pending: BTreeMap::new(), next: 0, buf: Vec::new(), pos: 0, consumed, done: false, window })
    }

    /// Compressed bytes read from the input so far (for progress).
    pub fn consumed(&self) -> Arc<AtomicU64> {
        self.consumed.clone()
    }

    fn refill(&mut self) -> io::Result<bool> {
        loop {
            if let Some(r) = self.pending.remove(&self.next) {
                self.next += 1;
                self.window.give();
                return match r {
                    Ok(b) => {
                        self.buf = b;
                        self.pos = 0;
                        Ok(true)
                    }
                    Err(e) => {
                        self.done = true;
                        Err(io::Error::new(io::ErrorKind::InvalidData, e))
                    }
                };
            }
            match self.results.recv() {
                Ok((seq, r)) => {
                    self.pending.insert(seq, r);
                }
                Err(_) => {
                    self.done = true;
                    return if self.pending.is_empty() {
                        Ok(false)
                    } else {
                        Err(io::Error::new(io::ErrorKind::InvalidData, "pbzx chunk missing"))
                    };
                }
            }
        }
    }
}

impl Drop for Pbzx {
    fn drop(&mut self) {
        self.window.close();
    }
}

impl Read for Pbzx {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        while self.pos >= self.buf.len() {
            if self.done || !self.refill()? {
                return Ok(0);
            }
        }
        let n = out.len().min(self.buf.len() - self.pos);
        out[..n].copy_from_slice(&self.buf[self.pos..self.pos + n]);
        self.pos += n;
        Ok(n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Stored chunks of one byte each.
    fn stream(chunks: &[u8]) -> io::Cursor<Vec<u8>> {
        let mut f = b"pbzx".to_vec();
        f.extend(1u64.to_be_bytes());
        for c in chunks {
            f.extend(1u64.to_be_bytes());
            f.extend(1u64.to_be_bytes());
            f.push(*c);
        }
        io::Cursor::new(f)
    }

    #[test]
    fn a_decoder_that_panics_is_an_error_and_not_a_hang_or_an_end() {
        fn picky(_: u64, data: Vec<u8>) -> std::result::Result<Vec<u8>, String> {
            assert_ne!(data, [9], "made to fail");
            Ok(data)
        }
        let mut early = vec![1; 200];
        early[3] = 9;
        // early in a long stream, with one worker and with several, and in the very last chunk
        for (chunks, threads) in [(early.clone(), 1), (early, 4), (vec![1, 1, 9], 2)] {
            let (tx, rx) = channel();
            thread::spawn(move || {
                let mut out = Vec::new();
                let r = Pbzx::with(stream(&chunks), threads, picky).unwrap().read_to_end(&mut out);
                let _ = tx.send(r.map_err(|e| e.to_string()));
            });
            let r = rx.recv_timeout(std::time::Duration::from_secs(20)).expect("it hangs");
            assert!(r.unwrap_err().contains("crashed"));
        }
    }
}
