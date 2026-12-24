//! The experimental graphical installer as a library: the binary in main.rs is a thin front, and the tests
//! drive the same code without a screen.

pub mod app;
pub mod backend;
pub mod bcd;
pub mod bootmove;
pub mod bootplan;
#[cfg(target_os = "linux")]
pub mod console;
pub mod cooling;
pub mod core;
pub mod debug;
pub mod efi;
pub mod eta;
pub mod gpt;
pub mod group;
pub mod keymap;
pub mod model;
pub mod platform;
pub mod region;
pub mod render;
pub mod runner;
pub mod screens;
pub mod shots;
pub mod theme;
pub mod widgets;
pub mod winzone;
