//! Exercise resumable downloads without external services or installer data.
use anathema_media::{download::download_verified, hash};
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::time::{Duration, Instant};

const PROBE: &str = "206 Partial Content\r\nContent-Range: bytes 0-0/8\r\nContent-Length: 1\r\n\r\na";
const REST: (u64, &str) = (
    3,
    "206 Partial Content\r\nContent-Range: bytes 3-7/8\r\nContent-Length: 5\r\n\r\ndefgh",
);

struct Cache(PathBuf);

impl Cache {
    fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("media-resume-{tag}-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        std::fs::write(dir.join("media.part"), b"abc").unwrap();
        std::fs::write(dir.join("media.part.etag"), "\"v1\"").unwrap();
        Self(dir)
    }

    fn fetch(&self, replies: Vec<(u64, &'static str)>) -> anyhow::Result<()> {
        let server = TcpListener::bind("127.0.0.1:0")?;
        let url = format!("http://{}/media", server.local_addr()?);
        server.set_nonblocking(true)?;
        let worker = std::thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(20);
            for (offset, reply) in std::iter::once((0, PROBE)).chain(replies) {
                let mut stream = loop {
                    match server.accept() {
                        Ok((s, _)) => break s,
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                            assert!(Instant::now() < deadline, "missing request for offset {offset}");
                            std::thread::sleep(Duration::from_millis(5));
                        }
                        Err(e) => panic!("{e}"),
                    }
                };
                // On Windows an accepted socket inherits the listener's non-blocking mode, so read_line would
                // fail with WouldBlock whenever the request hasn't arrived yet.
                stream.set_nonblocking(false).unwrap();
                stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
                let mut request = String::new();
                let mut reader = BufReader::new(&stream);
                while !request.ends_with("\r\n\r\n") {
                    assert_ne!(reader.read_line(&mut request).unwrap(), 0);
                }
                let request = request.to_ascii_lowercase();
                if offset == 0 {
                    assert!(request.contains("range: bytes=0-0\r\n"));
                } else {
                    assert!(request.contains(&format!("range: bytes={offset}-\r\n")));
                    // If-Match, not If-Range: a CDN that ignores If-Range would send changed bytes as a 206
                    assert!(request.contains("if-match: \"v1\""));
                }
                let (status, body) = reply.split_once("\r\n").unwrap();
                let tag = if body.contains("ETag:") { "" } else { "ETag: \"v1\"\r\n" };
                let _ = write!(stream, "HTTP/1.1 {status}\r\nConnection: close\r\n{tag}{body}");
            }
        });
        let result = download_verified(
            &url,
            &self.0.join("media"),
            8,
            &hash::sha256(b"abcdefgh"),
            &mut |_, _| {},
        );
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
fn inconsistent_responses_preserve_partial_download() {
    for (name, reply, reason) in [
        ("changed", "206 Partial Content\r\nContent-Range: bytes 3-7/9\r\nContent-Length: 5\r\n\r\ndefgh", "object size changed"),
        ("etag", "206 Partial Content\r\nETag: \"v2\"\r\nContent-Range: bytes 3-7/8\r\nContent-Length: 5\r\n\r\ndefgh", "ETag mismatch"),
        ("length", "206 Partial Content\r\nContent-Range: bytes 3-5/8\r\nContent-Length: 5\r\n\r\ndefgh", "Content-Length"),
        ("chunked", "206 Partial Content\r\nContent-Range: bytes 3-5/8\r\nTransfer-Encoding: chunked\r\n\r\n3\r\ndef\r\n2\r\ngh\r\n0\r\n\r\n", "exceeded"),
    ] {
        let cache = Cache::new(name);
        let error = cache.fetch(vec![(3, reply)]).unwrap_err().to_string();
        assert!(error.contains(reason), "{name}: {error}");
        assert!(!cache.0.join("media").exists());
        assert_eq!(std::fs::read(cache.0.join("media.part")).unwrap(), b"abc");
    }
}

#[test]
fn temporary_server_failure_resumes_at_same_offset() {
    let cache = Cache::new("retry");
    cache
        .fetch(vec![(3, "503 Service Unavailable\r\nContent-Length: 0\r\n\r\n"), REST])
        .unwrap();
    assert_eq!(std::fs::read(cache.0.join("media")).unwrap(), b"abcdefgh");
}

#[test]
fn empty_range_retries_then_advances_by_actual_bytes() {
    let cache = Cache::new("empty");
    cache
        .fetch(vec![
            (
                3,
                "206 Partial Content\r\nContent-Range: bytes 3-7/8\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n\r\n",
            ),
            (
                3,
                "206 Partial Content\r\nContent-Range: bytes 3-4/8\r\nContent-Length: 2\r\n\r\nde",
            ),
            (
                5,
                "206 Partial Content\r\nContent-Range: bytes 5-7/8\r\nContent-Length: 0\r\n\r\n",
            ),
            (
                5,
                "206 Partial Content\r\nContent-Range: bytes 5-7/8\r\nContent-Length: 3\r\n\r\nfgh",
            ),
        ])
        .unwrap();
    assert_eq!(std::fs::read(cache.0.join("media")).unwrap(), b"abcdefgh");
    assert!(!cache.0.join("media.part").exists());
    assert!(!cache.0.join("media.part.etag").exists());
}

/// A download that is complete but wrong must not be taken for a finished one again and again.
#[test]
fn a_download_with_the_wrong_sha1_is_not_resumed() {
    use anathema_media::download::download;
    let dir = std::env::temp_dir().join(format!("media-sha1-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir(&dir).unwrap();
    // all 8 bytes are there, one of them damaged
    std::fs::write(dir.join("media.part"), b"abcdefgX").unwrap();
    std::fs::write(dir.join("media.part.etag"), "\"v1\"").unwrap();
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/media", server.local_addr().unwrap());
    std::thread::spawn(move || {
        for stream in server.incoming() {
            let mut stream = stream.unwrap();
            let mut request = String::new();
            let mut reader = BufReader::new(&stream);
            while !request.ends_with("\r\n\r\n") && reader.read_line(&mut request).unwrap() != 0 {}
            let (range, body) = if request.to_ascii_lowercase().contains("range: bytes=0-0\r\n") { ("0-0", "a") } else { ("0-7", "abcdefgh") };
            write!(stream, "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {range}/8\r\nContent-Length: {}\r\nETag: \"v1\"\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
        }
    });
    let sha1 = hash::sha1_reader(&b"abcdefgh"[..], &mut |_| {}).unwrap();
    let e = download(&url, &dir, Some(&sha1)).unwrap_err().to_string();
    assert!(e.contains("sha1 mismatch"), "{e}");
    let got = download(&url, &dir, Some(&sha1)).unwrap();
    assert_eq!(std::fs::read(got).unwrap(), b"abcdefgh");
    std::fs::remove_dir_all(&dir).unwrap();
}
