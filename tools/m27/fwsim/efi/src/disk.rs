//! The PC's drives: which partitions and files there are, what a boot entry starts, and starting it.
use crate::*;
use alloc::collections::BTreeMap;
use alloc::vec;
use uefi::boot::{self, LoadImageSource, OpenProtocolAttributes, OpenProtocolParams, SearchType};
use uefi::proto::device_path::DevicePath;
use uefi::proto::loaded_image::LoadedImage;
use uefi::proto::media::fs::SimpleFileSystem;
use uefi::proto::BootPolicy;
use uefi::Handle;

pub struct Partition {
    pub handle: Handle,
    /// the drive's device path; sorts by port
    pub drive: Vec<u8>,
    /// the partition's whole device path, without the end node
    pub path: Vec<u8>,
    pub number: u32,
    /// its hard drive node
    pub node: Vec<u8>,
    pub guid: [u8; 16],
}

#[derive(Clone, PartialEq)]
pub struct Target {
    pub partition: usize,
    pub path: String,
    /// the Boot#### it came from, and what goes to the program
    pub number: Option<u16>,
    pub optional: Vec<u8>,
}

pub struct Drives {
    pub partitions: Vec<Partition>,
    /// which stand-in a file is, by partition and path
    names: BTreeMap<(usize, String), Option<String>>,
}

/// Every EFI partition of the SATA drives, by port and then by number.
fn partitions() -> Vec<Partition> {
    for h in boot::locate_handle_buffer(SearchType::AllHandles).unwrap().iter() {
        let _ = boot::connect_controller(*h, &[], None, true);
    }
    let mut v = Vec::new();
    for handle in boot::find_handles::<SimpleFileSystem>().unwrap_or_default() {
        let params = OpenProtocolParams { handle, agent: boot::image_handle(), controller: None };
        let Ok(dp) = (unsafe { boot::open_protocol::<DevicePath>(params, OpenProtocolAttributes::GetProtocol) }) else { continue };
        let (mut drive, mut path) = (Vec::new(), Vec::new());
        let mut found = None;
        for n in dp.node_iter() {
            let mut node = vec![n.device_type().0, n.sub_type().0];
            node.extend(n.length().to_le_bytes());
            node.extend(n.data());
            if (node[0], node[1], node.len()) == (4, 1, 42) {
                found = Some(node.clone());
                drive = path.clone();
            }
            path.extend(node);
        }
        let Some(node) = found else { continue };
        let number = u32::from_le_bytes(node[4..8].try_into().unwrap());
        v.push(Partition { handle, drive, path, number, guid: node[24..40].try_into().unwrap(), node });
    }
    v.sort_by(|a, b| (&a.drive, a.number).cmp(&(&b.drive, b.number)));
    v
}

impl Drives {
    pub fn new() -> Self {
        Drives { partitions: partitions(), names: BTreeMap::new() }
    }

    /// The stand-in behind a file, None when there is no such file.
    pub fn name(&mut self, partition: usize, path: &str) -> Option<String> {
        let key = (partition, path.to_ascii_lowercase());
        if let Some(n) = self.names.get(&key) {
            return n.clone();
        }
        let read = || {
            let fs = boot::open_protocol_exclusive::<SimpleFileSystem>(self.partitions[partition].handle).ok()?;
            uefi::fs::FileSystem::new(fs).read(CString16::try_from(path).ok()?.as_ref()).ok()
        };
        let name = read().map(|file| {
            let mark = b"FWSIM-NAME:";
            let at = file.windows(mark.len()).position(|w| w == mark).map(|p| p + mark.len());
            at.map(|p| file[p..].iter().take_while(|b| **b != b'.' && **b != 0).map(|b| *b as char).collect()).unwrap_or(if self.partitions[partition].guid[..7] == [0x22; 7] { "menu".into() } else { "?".into() })
        });
        self.names.insert(key, name.clone());
        name
    }

    fn drive_index(&self, partition: usize) -> usize {
        let mut d: Vec<&Vec<u8>> = self.partitions.iter().map(|p| &p.drive).collect();
        d.dedup();
        d.iter().position(|x| **x == self.partitions[partition].drive).unwrap()
    }

    /// Takes the drivers off every drive but this partition's, so its partitions are not there for a program.
    pub fn only(&self, partition: usize) {
        let keep = &self.partitions[partition].drive;
        for h in boot::find_handles::<uefi::proto::media::block::BlockIO>().unwrap_or_default() {
            let params = OpenProtocolParams { handle: h, agent: boot::image_handle(), controller: None };
            let Ok(dp) = (unsafe { boot::open_protocol::<DevicePath>(params, OpenProtocolAttributes::GetProtocol) }) else { continue };
            let mut path = Vec::new();
            for n in dp.node_iter() {
                path.extend([n.device_type().0, n.sub_type().0]);
                path.extend(n.length().to_le_bytes());
                path.extend(n.data());
            }
            if path != *keep && self.partitions.iter().any(|p| p.drive == path) {
                let _ = boot::disconnect_controller(h, None, None);
            }
        }
    }

    pub fn exists(&mut self, t: &Target) -> bool {
        self.name(t.partition, &t.path).is_some()
    }

    /// What an entry starts, when its file is there.
    pub fn target(&mut self, number: u16) -> Option<Target> {
        let e = entry(number)?;
        let partition = self.partitions.iter().position(|p| Some(p.guid) == e.partition)?;
        let t = Target { partition, path: e.path.unwrap_or(FALLBACK.into()), number: Some(number), optional: e.optional };
        self.exists(&t).then_some(t)
    }

    /// Files the firmware finds by itself, by port, partition and path.
    pub fn files(&mut self) -> Vec<Target> {
        let mut v = Vec::new();
        for partition in 0..self.partitions.len() {
            for path in [MICROSOFT, FALLBACK] {
                let t = Target { partition, path: path.into(), number: None, optional: Vec::new() };
                if self.exists(&t) {
                    v.push(t);
                }
            }
        }
        v
    }

    pub fn run(&mut self, t: &Target) -> bool {
        match t.number {
            Some(n) => set_current(n),
            None => delete("BootCurrent", &GLOBAL),
        }
        say!("START partition {} of drive {}, {}", self.partitions[t.partition].number, self.drive_index(t.partition), t.path);
        let mut path = self.partitions[t.partition].path.clone();
        let file: Vec<u8> = t.path.encode_utf16().chain([0]).flat_map(|u| u.to_le_bytes()).collect();
        path.extend([4, 4]);
        path.extend((file.len() as u16 + 4).to_le_bytes());
        path.extend(file);
        path.extend([0x7f, 0xff, 4, 0]);
        let device_path: &DevicePath = path.as_slice().try_into().unwrap();
        let source = LoadImageSource::FromDevicePath { device_path, boot_policy: BootPolicy::BootSelection };
        let image = match boot::load_image(boot::image_handle(), source) {
            Ok(i) => i,
            Err(e) => {
                say!("ERROR loading {}: {e}", t.path);
                return false;
            }
        };
        if !t.optional.is_empty() {
            let mut loaded = boot::open_protocol_exclusive::<LoadedImage>(image).unwrap();
            unsafe { loaded.set_load_options(t.optional.as_ptr(), t.optional.len() as u32) };
        }
        if let Err(e) = boot::start_image(image) {
            say!("ERROR starting {}: {e}", t.path);
            return false;
        }
        true
    }
}
