//! The experimental graphical installer as a library: the binary in main.rs is a thin front, and the tests
//! drive the same code without a screen.

pub mod app;
pub mod backend;
pub mod bootmove;
#[cfg(target_os = "linux")]
pub mod console;
pub mod cooling;
pub mod core;
pub mod debug;
pub mod efi;
pub mod eta;
pub mod gone;
pub mod gpt;
pub mod group;
pub mod keymap;
pub mod model;
pub mod ntfs;
pub mod offer;
pub mod plan;
pub mod platform;
pub mod region;
pub mod render;
pub mod runner;
pub mod say;
pub mod screens;
pub mod shots;
pub mod theme;
pub mod widgets;
pub mod winzone;
