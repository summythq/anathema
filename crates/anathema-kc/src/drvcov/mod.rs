//! Driver coverage check: which kext in a boot image would match each device of a PC, from a hardware inventory
//! (tools/hwprobe, the loader's \anathema\hwdump.txt, or lspci output). See docs/driver-coverage.md.

pub mod catalog;
pub mod ids;
pub mod inventory;
pub mod matching;
pub mod report;
