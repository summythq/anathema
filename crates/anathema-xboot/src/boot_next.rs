//! Beside another system, the start after macOS goes through our start menu once, also where the other system is first
//! in the boot order: macOS can't reach the firmware's variables, so the menu is where the app's requests are followed.

use alloc::string::String;
use alloc::vec::Vec;
use anathema_startcfg::{entry_active, entry_starts, find_entry, LOADER_KNOWS, MENU_KNOWS, MENU_PATH};
use uefi::boot::{self, OpenProtocolAttributes, OpenProtocolParams};
use uefi::fs::FileSystem;
use uefi::proto::device_path::{DevicePath, DeviceSubType, DeviceType};
use uefi::proto::loaded_image::LoadedImage;
use uefi::proto::media::block::BlockIO;
use uefi::runtime::{self, VariableAttributes, VariableVendor};
use uefi::{cstr16, guid, CString16, Handle};

const GLOBAL: &VariableVendor = &VariableVendor::GLOBAL_VARIABLE;
/// The start menu's own variables.
const MENU: VariableVendor = VariableVendor(guid!("a9a7be3a-6a2c-4f6e-9a5a-3c1d0b7e2f11"));

fn path_of(h: Handle) -> Option<Vec<(DeviceType, DeviceSubType, Vec<u8>)>> {
    let params = OpenProtocolParams { handle: h, agent: boot::image_handle(), controller: None };
    // only looking: an exclusive open would take a drive away from the firmware
    let path = unsafe { boot::open_protocol::<DevicePath>(params, OpenProtocolAttributes::GetProtocol) }.ok()?;
    Some(path.node_iter().map(|n| (n.device_type(), n.sub_type(), n.data().to_vec())).collect())
}

fn partition_of(path: &[(DeviceType, DeviceSubType, Vec<u8>)]) -> Option<[u8; 16]> {
    let node = path.iter().find(|n| n.0 == DeviceType::MEDIA && n.1 == DeviceSubType::MEDIA_HARD_DRIVE)?;
    node.2.get(20..36)?.try_into().ok()
}

fn words(name: &uefi::CStr16) -> Vec<u16> {
    let value = runtime::get_variable_boxed(name, GLOBAL).map(|(v, _)| v.into_vec()).unwrap_or_default();
    value.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect()
}

fn entry(n: u16) -> Option<Vec<u8>> {
    let name = CString16::try_from(alloc::format!("Boot{n:04X}").as_str()).ok()?;
    runtime::get_variable_boxed(&name, GLOBAL).ok().map(|(v, _)| v.into_vec())
}

/// Every boot entry there is, the one this start came through first.
fn entries() -> Vec<u16> {
    let named = runtime::variable_keys().filter_map(|k| k.ok()).filter_map(|k| {
        let name = String::from_utf16(k.name.to_u16_slice()).ok()?;
        let hex = name.strip_prefix("Boot").filter(|h| h.len() == 4 && k.vendor == *GLOBAL)?;
        u16::from_str_radix(hex, 16).ok()
    });
    words(cstr16!("BootCurrent")).into_iter().chain(named).collect()
}

/// Sets BootNext to our own boot entry, which is never made here. Why not, otherwise.
fn set() -> Result<(), &'static str> {
    let image = boot::open_protocol_exclusive::<LoadedImage>(boot::image_handle()).map_err(|_| "no loaded image")?;
    let device = image.device().ok_or("no boot partition")?;
    drop(image);
    let path = path_of(device).ok_or("no boot partition")?;
    let usb = path.iter().any(|n| n.0 == DeviceType::MESSAGING && [DeviceSubType::MESSAGING_USB, DeviceSubType::MESSAGING_USB_CLASS, DeviceSubType::MESSAGING_USB_WWID].contains(&n.1));
    let params = OpenProtocolParams { handle: device, agent: boot::image_handle(), controller: None };
    let removable = unsafe { boot::open_protocol::<BlockIO>(params, OpenProtocolAttributes::GetProtocol) }.is_ok_and(|b| b.media().is_removable_media());
    if usb || removable {
        return Err("started from a USB drive");
    }
    let own = partition_of(&path).ok_or("no boot partition")?;

    let (text, menu) = {
        let volume = boot::get_image_file_system(boot::image_handle()).map_err(|_| "the boot partition can't be read")?;
        let mut fs = FileSystem::new(volume);
        (fs.read(cstr16!("\\anathema\\start.cfg")).ok(), fs.read(cstr16!("\\EFI\\Anathema\\menu.efi")).ok())
    };
    let cfg = text.and_then(|t| String::from_utf8(t).ok()).and_then(|t| anathema_startcfg::read(&t)).ok_or("no other system")?;
    let off = runtime::get_variable_boxed(cstr16!("AnathemaNoNext"), &MENU).is_ok();
    if cfg.off || off {
        return Err("switched off");
    }
    if !menu.is_some_and(|m| m.windows(MENU_KNOWS.len()).any(|w| w == MENU_KNOWS.as_bytes())) {
        return Err("the start menu is older");
    }
    let drives = boot::find_handles::<BlockIO>().unwrap_or_default();
    if !drives.iter().any(|h| path_of(*h).and_then(|p| partition_of(&p)) == Some(cfg.partition)) {
        return Err("the other system is not in this PC");
    }
    let ours = |n: u16| entry(n).is_some_and(|v| entry_active(&v) && entry_starts(&v, &own, MENU_PATH));
    let number = find_entry(&words(cstr16!("BootOrder")), &entries(), ours);
    let current = words(cstr16!("BootCurrent")).first().copied().filter(|n| ours(*n));
    let number = current.or(number).ok_or("no boot entry of ours")?;
    let kept = VariableAttributes::NON_VOLATILE | VariableAttributes::BOOTSERVICE_ACCESS | VariableAttributes::RUNTIME_ACCESS;
    runtime::set_variable(cstr16!("BootNext"), GLOBAL, kept, &number.to_le_bytes()).map_err(|_| "the PC did not take it")?;
    (words(cstr16!("BootNext")) == [number]).then_some(()).ok_or("the PC did not keep it")
}

/// What `\anathema\next.txt` says afterwards, for the update helper. Never a reason not to start macOS.
pub fn ask_for_the_menu() -> String {
    // by this the update helper knows that this loader does it
    core::hint::black_box(LOADER_KNOWS);
    match set() {
        Ok(()) => "ok\n".into(),
        Err(why) => alloc::format!("no: {why}\n"),
    }
}
