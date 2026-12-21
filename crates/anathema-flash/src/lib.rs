//! Flashes the Anathema online installer (a ~1.5 GB live USB image) to a USB drive. This is the one implementation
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
//!
//! Nothing here downloads or builds macOS: that happens on the PC that boots the USB drive.

pub mod disks;
pub mod download;
pub mod elevate;
pub mod event;
pub mod flow;
pub mod identity;
pub mod platform;
pub mod safety;
pub mod sums;
pub mod write;

pub use disks::Disk;
pub use event::{Event, Sink};

/// Smallest drive that may be offered. The image is about 1.5 GB; this keeps out cards and tiny sticks that someone
/// else's data is on, and leaves room for a bigger image later.
pub const MIN_DRIVE_BYTES: u64 = 2_000_000_000;

/// What the person is told after a successful write. Plain words, no jargon, shown in this order.
pub const NEXT_STEPS: &[&str] = &[
    "Leave the USB drive plugged in and restart the PC you want to put Anathema on.",
    "Open the boot menu while it starts (usually F12, F11, F10, Esc or Del) and choose the USB drive.",
    "Follow the steps on screen. The installer downloads macOS from Apple and sets it up on that PC.",
];
