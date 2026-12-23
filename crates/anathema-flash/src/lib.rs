//! Flashes the Anathema online installer (a live USB image) to a USB drive. This is the one implementation
//! behind the TUI (`anathema-flash`) and the three native apps (SwiftUI, GTK4, WinUI), which run the same binary and
//! read its JSON-lines events (apps/shared/CONTRACT.md).
//!
//! The flow, each step in its own module:
//!   `sums`      the signed SHA256SUMS of a release (ed25519, the project key) and the digest of the image in it
//!   `download`  the image, resumable, hashed while it arrives, checked against that digest
//!   `disks`     what could take the image, `safety` which of those may be written (never the system disk)
//!   `identity`  telling one drive from another, in the listing and through the open handle
//!   `write`     image to drive, read back from the drive, compared by SHA-256
//!   `elevate`   running `write` as administrator and following its events
//!   `macos`     the optional copy of macOS: downloaded, checked, put behind the image (`anathema-mediapack`)
//!   `room`      "Make room for macOS": Windows makes its own partition smaller (`room_windows` asks it)
//!
//! Without that copy nothing here downloads macOS, and nothing here ever builds it: that happens on the PC that boots
//! the USB drive.

pub mod disks;
pub mod download;
pub mod elevate;
pub mod event;
pub mod flow;
pub mod identity;
pub mod macos;
pub mod platform;
pub mod room;
#[cfg(windows)]
pub mod room_windows;
pub mod safety;
pub mod sums;
pub mod texts;
pub mod write;

pub use disks::Disk;
pub use event::{Event, Sink};

/// Smallest drive that may be offered. The image is about 1.5 GB; this keeps out cards and tiny sticks that someone
/// else's data is on, and leaves room for a bigger image later.
pub const MIN_DRIVE_BYTES: u64 = 2_000_000_000;

/// What the person is told after a successful write. Plain words, no jargon, shown in this order.
pub const NEXT_STEPS: &[&str] = &[
    "If the PC you want to put Anathema on has Windows, save its BitLocker recovery key first: Windows can ask for it later.",
    "Turn Secure Boot off in that PC's setup screen (BIOS), then restart the PC with the USB drive plugged in.",
    "Open the boot menu while it starts (usually F12, F11, F10, Esc or Del) and choose the USB drive.",
    "Follow the steps on screen. The installer sets up macOS on that PC.",
];
