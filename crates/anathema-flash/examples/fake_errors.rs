//! Stands in for `anathema-flash` in the screenshots of the apps' error screens: a drive that fails the way
//! `ANATHEMA_FAKE_ERROR` says, with the words the real writer uses. Touches nothing.

use anathema_flash::event::{Event, Failure, JsonLines, Sink};
use anathema_flash::{room, texts};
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
        // "Make room for macOS": the listing is the real rules on a made up PC
        Some("room") => {
            let request = std::env::args().nth(2);
            if request.as_deref() == Some("list") {
                for room in room::describe(&pc(&how), &room::Limits::default()) {
                    out.emit(Event::Room { room });
                }
                out.emit(Event::Done);
            } else {
                out.emit(Event::Step { id: "room-shrink", title: "Making room".into() });
                std::thread::sleep(std::time::Duration::from_secs(6));
                out.emit(Event::RoomMade { freed: 150_000_000_000, size: 848_000_000_000 });
                out.emit(Event::Next(room::NEXT_STEPS.iter().map(|s| s.to_string()).collect()));
                out.emit(Event::Done);
            }
        }
        Some("write") if how.starts_with("room") => {
            out.emit(Event::Next(anathema_flash::NEXT_STEPS.iter().map(|s| s.to_string()).collect()));
            out.emit(Event::Done);
        }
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

/// A PC with Windows on a 1 TB drive: "room-refused" has too little left to give, "room-already" has the room.
fn pc(how: &str) -> room::Facts {
    let full = how == "room-refused";
    let gib = 1u64 << 30;
    let part = |number: u32, offset: u64, size: u64, kind: &str| room::Part { number, guid: number.to_string(), offset, size, kind: kind.into(), ..Default::default() };
    let windows = room::Part {
        letter: "C".into(),
        boot: true,
        bitlocker: 1,
        min: Some(if full { 860 * gib } else { 320 * gib }),
        volume: Some(room::Volume { fs: "NTFS".into(), label: "Windows".into(), free: if full { 60 * gib } else { 610 * gib }, healthy: true }),
        ..part(3, 273 << 20, if how == "room-already" { 700 * gib } else { 929 * gib }, room::BASIC_DATA)
    };
    let drive = room::Drive {
        number: 0,
        model: "Samsung SSD 990 EVO 1TB".into(),
        guid: "0".into(),
        size: 1_000_204_886_016,
        sector: 512,
        bus: "nvme".into(),
        style: "GPT".into(),
        windows: true,
        serial: "S1".into(),
        parts: vec![part(1, 1 << 20, 100 << 20, "c12a7328-f81f-11d2-ba4b-00a0c93ec93b"), part(2, 101 << 20, 172 << 20, "e3c9e316-0b5c-4db8-817d-f92df00215ae"), windows, part(4, 930 * gib, gib, "de94bba4-06d1-4d40-a16a-bfd50179d6ac")],
        ..Default::default()
    };
    room::Facts { drives: vec![drive], elevated: true, ..Default::default() }
}
