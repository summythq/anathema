//! Stands in for `anathema-flash` in the screenshots of the apps' error screens: a drive that fails the way
//! `ANATHEMA_FAKE_ERROR` says, with the words the real writer uses. Touches nothing.

use anathema_flash::event::{Event, Failure, JsonLines, Sink};
use anathema_flash::texts;
use serde_json::json;

fn main() {
    let how = std::env::var("ANATHEMA_FAKE_ERROR").unwrap_or_default();
    let mut out = JsonLines;
    let fail = |f: Failure, out: &mut JsonLines| {
        out.emit(f.event());
        std::process::exit(1);
    };
    match std::env::args().nth(1).as_deref() {
        Some("macos-info") => out.emit(Event::Macos { available: false, build: String::new(), download: 0, drive: 0 }),
        Some("fetch") if how == "download" => fail(texts::download("fetch").details("downloading SHA256SUMS: error sending request for url (https://github.com/summythq/anathema/releases)"), &mut out),
        Some("fetch") => out.emit(Event::Fetched { path: "C:\\image.img.zst".into(), sha256: "0".repeat(64), version: "0.1.0".into() }),
        Some("disks") => out.emit(Event::Disk { disk: json!({"id": "PhysicalDrive2", "model": "Lexar USB Flash Drive", "size": 16_000_000_000u64, "bus": "usb", "removable": true, "system": false, "ok": true, "volumes": ["E: PHOTOS"], "partitions": [{"id": "1", "size": 16_000_000_000u64}], "serial": "AA123456789", "identity": "00", "confirm": "Lexar USB Flash Drive"}) }),
        Some("write") => {
            out.emit(Event::Step { id: "write", title: "Writing to Lexar USB Flash Drive".into() });
            out.emit(Event::Progress { done: if how == "not-ready" { 0 } else { 62_000_000 }, total: 145_000_000, unit: "bytes" });
            let error = "writing to Lexar USB Flash Drive: The device is not ready. (os error 21)";
            let at = if how == "not-ready" { 0u64 } else { 62_914_560 };
            out.emit(Event::Log(format!("failed while writing the image, at byte {at} (0x{at:x}): The device is not ready. (os error 21)")));
            let details = format!("step: writing the image\nbyte: {at} (0x{at:x})\n{error}");
            let f = match how.as_str() {
                "not-ready" => texts::drive(false, false, false, true),
                "stopped" => texts::drive(true, false, false, false),
                "busy" => texts::in_use(),
                _ => texts::check_failed(),
            };
            fail(f.details(details), &mut out);
        }
        _ => std::process::exit(2),
    }
}
