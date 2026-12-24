//! The installer image as one EFI program, for a USB stick (`EFI/BOOT/BOOTX64.EFI`) and for network boot (the
//! file a PXE server hands out). It carries three sections that image/mkefi.py adds: `.linux` (the kernel, itself
//! an EFI program), `.initrd` (the initramfs) and `.cmdline` (the kernel command line).
//!
//! What it does: builds the command line (the built-in one, then `\anathema\cmdline.txt` from the volume it was
//! started from, if there is one, then its own load options), offers the initramfs to the kernel through the
//! LoadFile2 protocol on Linux's initrd device path, loads the kernel from memory and starts it.
//!
//! `anathema.boot=fs` or `anathema.boot=net` is added so the system knows whether there is a stick to look for.
//! Secure Boot is not supported: the kernel is loaded with LoadImage, which a locked firmware refuses (Anathema's
//! own loader is unsigned too, so the installed system needs Secure Boot off anyway).

#![cfg_attr(target_os = "uefi", no_std)]
#![cfg_attr(target_os = "uefi", no_main)]

#[cfg(not(target_os = "uefi"))]
fn main() {}

#[cfg(target_os = "uefi")]
extern crate alloc;

#[cfg(target_os = "uefi")]
mod efi;
