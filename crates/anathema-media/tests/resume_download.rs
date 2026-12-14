//! Exercise resumable downloads without external services or installer data.
use anathema_media::{download::download_verified, hash};
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::time::{Duration, Instant};

const PROBE: &str = "206 Partial Content\r\nContent-Range: bytes 0-0/8\r\nContent-Length: 1\r\n\r\na";
const REST: &str = "206 Partial Content\r\nContent-Range: bytes 3-7/8\r\nContent-Length: 5\r\n\r\ndefgh";

struct Cache(PathBuf);

impl Cache {
    fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("media-resume-{tag}-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        std::fs::write(dir.join("media.part"), b"abc").unwrap();
        std::fs::write(dir.join("media.part.etag"), "\"v1\"").unwrap();
        Self(dir)
    }

    fn fetch(&self, replies: Vec<&'static str>) -> anyhow::Result<()> {
        let server = TcpListener::bind("127.0.0.1:0")?;
        let url = format!("http://{}/media", server.local_addr()?);
        server.set_nonblocking(true)?;
        let worker = std::thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(20);
            for (i, reply) in std::iter::once(PROBE).chain(replies).enumerate() {
                let mut stream = loop {
                    match server.accept() {
                        Ok((s, _)) => break s,
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                            assert!(Instant::now() < deadline, "missing request {i}");
                            std::thread::sleep(Duration::from_millis(5));
                        }
                        Err(e) => panic!("{e}"),
                    }
                };
                stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
                let mut request = String::new();
                let mut reader = BufReader::new(&stream);
                while !request.ends_with("\r\n\r\n") {
                    assert_ne!(reader.read_line(&mut request).unwrap(), 0);
                }
                let request = request.to_ascii_lowercase();
                assert!(request.contains(if i == 0 { "range: bytes=0-0\r\n" } else { "range: bytes=3-\r\n" }));
                if i != 0 {
                    assert!(request.contains("if-range: \"v1\""));
                }
                write!(stream, "HTTP/1.1 {}\r\n", reply.split_once("\r\n").unwrap().0).unwrap();
                write!(stream, "Connection: close\r\nETag: \"v1\"\r\n{}", reply.split_once("\r\n").unwrap().1).unwrap();
            }
        });
        let result = download_verified(&url, &self.0.join("media"), 8, &hash::sha256(b"abcdefgh"), &mut |_, _| {});
        worker.join().unwrap();
        result
    }
}

impl Drop for Cache {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn changed_total_preserves_partial_download() {
    let cache = Cache::new("changed");
    let result = cache.fetch(vec!["206 Partial Content\r\nContent-Range: bytes 3-7/9\r\nContent-Length: 5\r\n\r\ndefgh"]);
    assert!(result.is_err(), "accepted a different total");
    assert!(!cache.0.join("media").exists());
    assert_eq!(std::fs::read(cache.0.join("media.part")).unwrap(), b"abc");
}

#[test]
fn temporary_server_failure_resumes_at_same_offset() {
    let cache = Cache::new("retry");
    cache.fetch(vec!["503 Service Unavailable\r\nContent-Length: 0\r\n\r\n", REST]).unwrap();
    assert_eq!(std::fs::read(cache.0.join("media")).unwrap(), b"abcdefgh");
}
