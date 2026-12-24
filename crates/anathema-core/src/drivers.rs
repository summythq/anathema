//! `driver-list`: whether somebody has made a driver for a part of this PC, by the list of drivers people send in
//! (github.com/summythq/anathema-drivers). Reading only: nothing of it is installed, nothing about the PC is sent,
//! and the list is data from outside, so anything that isn't exactly what is expected is left out.

use crate::ev;
use anyhow::Result;
use serde_json::{json, Value};
use std::time::Duration;

/// Where the list is. The one place the address stands.
const LIST_URL: &str = "https://raw.githubusercontent.com/summythq/anathema-drivers/main/list.json";
/// A list larger than this is not read.
const LIMIT: usize = 256 * 1024;
const WAIT: Duration = Duration::from_secs(10);

#[derive(Debug, PartialEq)]
pub struct Driver {
    pub name: String,
    /// "approved" or "test"
    pub level: String,
    /// "pci:14e4:4359"
    pub hardware: Vec<String>,
}

/// A name as it may be shown: the list's own limit of 40 characters, and nothing that isn't a visible letter (no line
/// breaks, no marks that turn the direction of text).
fn shown(name: &str) -> Option<String> {
    let hidden = |c: char| c.is_control() || matches!(c, '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{feff}');
    let name = name.trim();
    (!name.chars().any(hidden) && (2..=40).contains(&name.chars().count())).then(|| name.to_string())
}

/// The drivers of a list of format 1. Empty for anything else: another format, a broken or an oversized file. A driver
/// with a fault is left out and the others stay.
pub fn parse(bytes: &[u8]) -> Vec<Driver> {
    if bytes.len() > LIMIT {
        return vec![];
    }
    let Ok(list) = serde_json::from_slice::<Value>(bytes) else { return vec![] };
    if list["format"].as_u64() != Some(1) {
        return vec![];
    }
    list["drivers"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|d| {
            let level = d["level"].as_str().filter(|l| matches!(*l, "approved" | "test"))?.to_string();
            let hardware: Vec<String> = d["hardware"].as_array()?.iter().filter_map(|h| h.as_str()).map(|h| h.to_ascii_lowercase()).collect();
            Some(Driver { name: shown(d["name"].as_str()?)?, level, hardware })
        })
        .collect()
}

/// The driver to name for a part: an approved one before a test one.
pub fn for_hardware<'a>(list: &'a [Driver], id: &str) -> Option<&'a Driver> {
    let fits = |d: &&Driver| d.hardware.iter().any(|h| h == id);
    list.iter().filter(fits).find(|d| d.level == "approved").or_else(|| list.iter().find(fits))
}

fn fetch(url: &str, wait: Duration) -> Result<Vec<u8>> {
    anathema_media::http::get_small(url, LIMIT, wait)
}

/// Prints one `driver` event for each part of this PC that the list has a driver for. A list that can't be fetched or
/// read is no list: nothing is printed and nothing fails.
pub fn run() -> Result<()> {
    let list = match fetch(LIST_URL, WAIT) {
        Ok(bytes) => parse(&bytes),
        Err(e) => {
            ev::emit(json!({"event": "log", "level": "info", "text": format!("the list of drivers could not be fetched: {e:#}")}));
            return Ok(());
        }
    };
    for id in crate::check::pci_ids()? {
        if let Some(d) = for_hardware(&list, &id) {
            ev::emit(json!({"event": "driver", "hardware": id, "name": d.name, "level": d.level}));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    const LIST: &str = r#"{"format":1,"drivers":[
        {"id":"a.b.c","name":"Broadcom Wi-Fi","level":"test","hardware":["pci:14e4:4359","usb:0bda:8176"]},
        {"id":"a.b.d","name":"Broadcom Wi-Fi 2","level":"approved","hardware":["PCI:14E4:4359"]}]}"#;

    #[test]
    fn a_match_by_hardware_id_approved_first() {
        let list = parse(LIST.as_bytes());
        assert_eq!(for_hardware(&list, "pci:14e4:4359").map(|d| (d.name.as_str(), d.level.as_str())), Some(("Broadcom Wi-Fi 2", "approved")));
        assert_eq!(for_hardware(&list, "usb:0bda:8176").map(|d| d.level.as_str()), Some("test"));
        assert_eq!(for_hardware(&list, "pci:8086:08b1"), None);
    }

    #[test]
    fn a_broken_unknown_or_oversized_list_is_no_list() {
        let big = format!(r#"{{"format":1,"drivers":[],"pad":"{}"}}"#, "x".repeat(LIMIT));
        for bad in ["", "not json", "[]", r#"{"format":2,"drivers":[{"name":"Xy","level":"test","hardware":["pci:1:2"]}]}"#, r#"{"format":1}"#, big.as_str()] {
            assert_eq!(parse(bad.as_bytes()), vec![], "{}", &bad[..bad.len().min(60)]);
        }
    }

    #[test]
    fn a_driver_with_a_fault_is_left_out_and_text_is_limited() {
        let one = |name: &str, level: &str| format!(r#"{{"format":1,"drivers":[{{"name":{},"level":"{level}","hardware":["pci:1:2"]}}]}}"#, serde_json::to_string(name).unwrap());
        assert_eq!(parse(one("Good name", "test").as_bytes()).len(), 1);
        for (name, level) in [("x", "test"), ("a name that is far too long to be a name of a driver", "test"), ("two\nlines", "test"), ("turned \u{202e} round", "test"), ("Good name", "new")] {
            assert_eq!(parse(one(name, level).as_bytes()), vec![], "{name:?} {level}");
        }
    }

    fn server(answer: Option<Vec<u8>>) -> String {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/list.json", l.local_addr().unwrap());
        std::thread::spawn(move || {
            let Ok((mut c, _)) = l.accept() else { return };
            let _ = std::io::Read::read(&mut c, &mut [0u8; 2048]);
            match answer {
                Some(body) => {
                    let _ = c.write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).as_bytes());
                    let _ = c.write_all(&body);
                }
                // never answers
                None => std::thread::sleep(Duration::from_secs(5)),
            }
        });
        url
    }

    #[test]
    fn a_line_that_trickles_is_given_up_on() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/list.json", l.local_addr().unwrap());
        std::thread::spawn(move || {
            let Ok((mut c, _)) = l.accept() else { return };
            let _ = std::io::Read::read(&mut c, &mut [0u8; 2048]);
            let _ = c.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\n\r\n");
            for _ in 0..100 {
                std::thread::sleep(Duration::from_millis(300));
                if c.write_all(b" ").is_err() {
                    return;
                }
            }
        });
        let began = std::time::Instant::now();
        assert!(fetch(&url, Duration::from_secs(1)).is_err());
        assert!(began.elapsed() < Duration::from_secs(4), "{:?}", began.elapsed());
    }

    #[test]
    fn fetched_in_time_and_only_up_to_the_limit() {
        assert_eq!(fetch(&server(Some(LIST.as_bytes().to_vec())), WAIT).unwrap(), LIST.as_bytes());
        assert!(fetch(&server(Some(vec![b' '; LIMIT + 1])), WAIT).is_err(), "too large");
        let began = std::time::Instant::now();
        assert!(fetch(&server(None), Duration::from_secs(1)).is_err(), "slow");
        assert!(began.elapsed() < Duration::from_secs(4));
        assert!(fetch("http://127.0.0.1:9/list.json", Duration::from_secs(1)).is_err(), "nothing there");
    }
}
