use crate::font::{GLYPHS, H, W};
use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use anathema_start_menu::*;
use anathema_startcfg as startcfg;
use anathema_startcfg::{Cfg, Choice};
use core::fmt::Write;
use core::time::Duration;
use uefi::boot::{self, LoadImageSource, OpenProtocolAttributes, OpenProtocolParams, SearchType};
use uefi::prelude::*;
use uefi::proto::console::gop::{BltOp, BltPixel, BltRegion, GraphicsOutput};
use uefi::proto::console::text::{Key, ScanCode};
use uefi::proto::device_path::{build, DevicePath, DeviceSubType, DeviceType};
use uefi::proto::loaded_image::LoadedImage;
use uefi::proto::media::block::BlockIO;
use uefi::proto::media::file::{File, FileAttribute, FileMode};
use uefi::proto::media::fs::SimpleFileSystem;
use uefi::runtime::{self, ResetType, VariableAttributes, VariableVendor};
use uefi::{cstr16, guid, CString16, Handle};


/// Where the loader is beside us; the updater looks for it there.
const LOADER: &str = "\\EFI\\Anathema\\BOOTX64.EFI";
/// An update helper from before that place existed writes a new loader over the copy of this menu here. It is then
/// the newest one, and its own rollback puts the menu back if it does not start.
const FALLBACK: &str = "\\EFI\\BOOT\\BOOTX64.EFI";
const SETTINGS: &str = "\\anathema\\start.cfg";
/// The screen size for macOS, WIDTHxHEIGHT; no file: the loader chooses.
const XGOP: &str = "\\anathema\\xgop";
/// OpenCore's own variables.
const OPENCORE: VariableVendor = VariableVendor(guid!("4d1fda02-38c7-4a6a-9cc6-4bcca8b30102"));
const OURS: VariableVendor = VariableVendor(guid!("a9a7be3a-6a2c-4f6e-9a5a-3c1d0b7e2f11"));

fn file_exists(device: Handle, path: &str) -> bool {
    read(device, path, 1).is_some()
}

/// The first `max` bytes of a file on a volume. None for an empty file too.
fn read(device: Handle, path: &str, max: usize) -> Option<Vec<u8>> {
    let mut fs = boot::open_protocol_exclusive::<SimpleFileSystem>(device).ok()?;
    let mut root = fs.open_volume().ok()?;
    let name = CString16::try_from(path).ok()?;
    let mut file = root.open(&name, FileMode::Read, FileAttribute::empty()).ok()?.into_regular_file()?;
    let mut buf = vec![0u8; max];
    let n = file.read(&mut buf).ok()?;
    buf.truncate(n);
    (n > 0).then_some(buf)
}

fn partition_signature(path: &DevicePath) -> Option<[u8; 16]> {
    path.node_iter()
        .find(|n| n.device_type() == DeviceType::MEDIA && n.sub_type() == DeviceSubType::MEDIA_HARD_DRIVE)
        .and_then(|n| n.data().get(20..36)?.try_into().ok())
}

/// The volume with this partition id and the file on it, if it is there. (On an old MBR drive the id is the drive's, and
/// several partitions have it: the file says which.)
fn volume(partition: [u8; 16], path: &str) -> Option<Handle> {
    let all = boot::locate_handle_buffer(SearchType::from_proto::<SimpleFileSystem>()).ok()?;
    all.iter().copied().find(|h| boot::open_protocol_exclusive::<DevicePath>(*h).ok().and_then(|p| partition_signature(&p)) == Some(partition) && file_exists(*h, path))
}

/// The size in bytes and the first block of a partition, or of a whole drive; the block is None when it can't be read.
/// None: `h` is the other kind, or has nothing in it (a card reader). Read once: the firmware has its own retries.
fn first_block(h: Handle, partition: bool) -> Option<(u64, Option<Vec<u8>>)> {
    let params = OpenProtocolParams { handle: h, agent: boot::image_handle(), controller: None };
    // not exclusively: that would take the drive away from the file system on it. Only read
    let mut b = unsafe { boot::open_protocol::<BlockIO>(params, OpenProtocolAttributes::GetProtocol) }.ok()?;
    let m = b.media();
    let (id, size, blocks) = (m.media_id(), m.block_size() as usize, m.last_block().checked_add(1)?);
    if m.is_logical_partition() != partition || !m.is_media_present() || !(512..=4096).contains(&size) {
        return None;
    }
    // some firmware wants the buffer aligned
    let mut buf = vec![0u8; size + 4096];
    let skip = buf.as_ptr().align_offset(4096);
    let sector = &mut buf[skip..skip + size];
    let read = b.read_blocks(id, 0, sector).is_ok();
    Some((blocks.checked_mul(size as u64)?, read.then(|| sector.to_vec())))
}

/// Every drive but the one the menu is on: its size, and whether it can be read.
fn other_drives(own: Option<Handle>) -> Vec<(u64, bool)> {
    let nodes = |h: Handle| -> Option<Vec<Vec<u8>>> {
        let params = OpenProtocolParams { handle: h, agent: boot::image_handle(), controller: None };
        let path = unsafe { boot::open_protocol::<DevicePath>(params, OpenProtocolAttributes::GetProtocol) }.ok()?;
        Some(path.node_iter().map(|n| [&[n.device_type().0, n.sub_type().0], n.data()].concat()).collect())
    };
    let ours = own.and_then(nodes).unwrap_or_default();
    let Ok(all) = boot::locate_handle_buffer(SearchType::from_proto::<BlockIO>()) else { return vec![] };
    // a partition's path is its drive's and one more step
    all.iter().filter(|h| !nodes(**h).is_some_and(|n| ours.starts_with(&n))).filter_map(|h| first_block(*h, false).map(|(size, block)| (size, block.is_some()))).collect()
}

/// Whether a partition in this PC is encrypted by BitLocker. Any of them: Windows can be on another drive than its boot
/// partition, and a question too many costs less than a recovery key nobody has.
fn bitlocker_here() -> bool {
    let Ok(all) = boot::locate_handle_buffer(SearchType::from_proto::<BlockIO>()) else { return false };
    all.iter().any(|h| first_block(*h, true).is_some_and(|(_, block)| block.is_some_and(|b| is_bitlocker(&b))))
}

/// Asked before an encrypted Windows is started without a restart. True only for the second line, chosen by hand.
fn has_recovery_key(screen: &mut Screen) -> bool {
    let mut at = 0;
    loop {
        let mut lines: Vec<(String, bool)> = LOCKED.iter().map(|l| ((*l).into(), false)).collect();
        lines.push((String::new(), false));
        lines.extend(LOCKED_ANSWERS.iter().enumerate().map(|(i, l)| (format!("{}  {l}", i + 1), i == at)));
        screen.show(&lines);
        let pressed = loop {
            match key() {
                Some(p) => break p,
                None => boot::stall(Duration::from_millis(100)),
            }
        };
        match pressed {
            Pressed::Up => at = 0,
            Pressed::Down => at = 1,
            Pressed::Enter => return at == 1,
            Pressed::Number(n) if n < 2 => return n == 1,
            _ => {}
        }
    }
}

fn variable(name: &uefi::CStr16, vendor: &VariableVendor) -> Option<Vec<u8>> {
    // any size: an entry that starts a Linux kernel holds its whole command line
    runtime::get_variable_boxed(name, vendor).ok().map(|(d, _)| d.into_vec())
}

const KEPT: VariableAttributes = VariableAttributes::NON_VOLATILE.union(VariableAttributes::BOOTSERVICE_ACCESS).union(VariableAttributes::RUNTIME_ACCESS);

fn words(v: &[u8]) -> Vec<u16> {
    v.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect()
}

/// Gives every device its drivers. A firmware in a hurry (Fast Boot) does that only for the drive it starts from: the
/// other system's drive is then not there, nor is a USB keyboard.
fn connect_all() {
    for h in boot::locate_handle_buffer(SearchType::AllHandles).iter().flat_map(|b| b.iter()) {
        let _ = boot::connect_controller(*h, &[], None, true);
    }
}

/// Whether a partition with this id is in the PC, whatever is on it and whether it can be read.
fn partition_here(partition: [u8; 16]) -> bool {
    let Ok(all) = boot::locate_handle_buffer(SearchType::from_proto::<BlockIO>()) else { return true };
    all.iter().any(|h| {
        // only looking. An exclusive open takes a whole drive away from the firmware's partition driver, and its
        // partitions (ours too) are gone with it
        let params = OpenProtocolParams { handle: *h, agent: boot::image_handle(), controller: None };
        unsafe { boot::open_protocol::<DevicePath>(params, OpenProtocolAttributes::GetProtocol) }.ok().and_then(|p| partition_signature(&p)) == Some(partition)
    })
}

/// What `look` finds. A drive that has just been switched on may need a moment.
fn wait_for<T>(mut look: impl FnMut() -> Option<T>) -> Option<T> {
    for wait in 0..12 {
        if let Some(found) = look() {
            return Some(found);
        }
        if wait % 4 == 0 {
            connect_all();
        } else {
            boot::stall(Duration::from_millis(400));
        }
    }
    None
}

fn boot_name(n: u16) -> CString16 {
    CString16::try_from(format!("Boot{n:04X}").as_str()).unwrap()
}

/// The other system's own boot entry: the one that starts exactly its file. Looked for in the order first, then among
/// the entries the order does not list.
fn entry_for(s: &Settings) -> Option<u16> {
    let order = words(&variable(cstr16!("BootOrder"), &VariableVendor::GLOBAL_VARIABLE).unwrap_or_default());
    let all = entry_numbers();
    let starts = |n: u16| variable(&boot_name(n), &VariableVendor::GLOBAL_VARIABLE).filter(|v| entry_starts(v, &s.partition, &s.path));
    // one that is switched off only when there is no other: some firmware will not start it
    find_entry(&order, &all, |n| starts(n).is_some_and(|v| entry_active(&v))).or_else(|| find_entry(&order, &all, |n| starts(n).is_some()))
}

fn entry_numbers() -> Vec<u16> {
    let name = |k: uefi::runtime::VariableKey| {
        let name = k.name.to_u16_slice().to_vec();
        let name = String::from_utf16(&name).ok()?;
        name.strip_prefix("Boot").filter(|h| h.len() == 4 && k.vendor == VariableVendor::GLOBAL_VARIABLE).and_then(|h| u16::from_str_radix(h, 16).ok())
    };
    runtime::variable_keys().filter_map(|k| k.ok()).filter_map(name).collect()
}

/// Makes the other system's boot entry again when the PC has lost it (its settings were reset, or its firmware was
/// updated), at the end of the boot order. Without it that system could only be started from here, which BitLocker
/// notices, and never by itself.
fn make_entry(s: &Settings, device: Handle) -> Option<u16> {
    let path = boot::open_protocol_exclusive::<DevicePath>(device).ok()?;
    let mut list: Vec<u8> = vec![];
    // as every system's installer writes it: the partition, then the file
    let disk = path.node_iter().find(|n| n.device_type() == DeviceType::MEDIA && n.sub_type() == DeviceSubType::MEDIA_HARD_DRIVE)?;
    list.extend([4, 1]);
    list.extend((disk.data().len() as u16 + 4).to_le_bytes());
    list.extend(disk.data());
    let file: Vec<u8> = s.path.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect();
    list.extend([4, 4]);
    list.extend((file.len() as u16 + 4).to_le_bytes());
    list.extend(file);
    list.extend([0x7f, 0xff, 4, 0]);
    let mut v = 1u32.to_le_bytes().to_vec();
    v.extend((list.len() as u16).to_le_bytes());
    let label = if s.path.to_ascii_lowercase().ends_with("\\bootmgfw.efi") { "Windows Boot Manager" } else { s.name.as_str() };
    v.extend(label.encode_utf16().chain([0]).flat_map(u16::to_le_bytes));
    v.extend(list);
    let global = &VariableVendor::GLOBAL_VARIABLE;
    let mut order = words(&variable(cstr16!("BootOrder"), global).unwrap_or_default());
    let mut taken = entry_numbers();
    taken.extend(&order);
    taken.extend(words(&variable(cstr16!("BootNext"), global).unwrap_or_default()));
    let n = new_number(&taken)?;
    runtime::set_variable(&boot_name(n), global, KEPT, &v).ok()?;
    order.push(n);
    let bytes: Vec<u8> = order.iter().flat_map(|n| n.to_le_bytes()).collect();
    // an entry outside the order still works for BootNext on most PCs
    let _ = runtime::set_variable(cstr16!("BootOrder"), global, KEPT, &bytes);
    Some(n)
}

/// Writes a file on a volume, or with None removes it. False when that did not happen.
fn put(device: Handle, path: &str, data: Option<&[u8]>) -> bool {
    let work = || {
        let mut fs = boot::open_protocol_exclusive::<SimpleFileSystem>(device).ok()?;
        let mut root = fs.open_volume().ok()?;
        let name = CString16::try_from(path).ok()?;
        // a file written over keeps its old length, so it goes first
        match root.open(&name, FileMode::ReadWrite, FileAttribute::empty()) {
            Ok(old) => old.delete().ok()?,
            Err(e) if e.status() == Status::NOT_FOUND => {}
            Err(_) => return None,
        }
        if let Some(data) = data {
            let mut file = root.open(&name, FileMode::CreateReadWrite, FileAttribute::empty()).ok()?.into_regular_file()?;
            file.write(data).ok()?;
            file.flush().ok()?;
        }
        Some(())
    };
    work().is_some()
}

fn size_trial() -> Option<Trial> {
    Trial::read(&variable(cstr16!("AnathemaSize"), &OURS)?)
}

fn set_size_trial(t: Option<&Trial>) {
    let _ = match t {
        Some(t) => runtime::set_variable(cstr16!("AnathemaSize"), &OURS, KEPT, &t.bytes()),
        None => runtime::delete_variable(cstr16!("AnathemaSize"), &OURS),
    };
}

/// Loads a program from a volume by its full device path, so that it knows which volume it is on, and starts it.
/// `options`: what the program's own boot entry would hand to it.
fn start_file(device: Handle, path: &str, options: &[u8]) -> uefi::Result {
    let base = boot::open_protocol_exclusive::<DevicePath>(device)?;
    let name = CString16::try_from(path).map_err(|_| uefi::Error::from(Status::INVALID_PARAMETER))?;
    let mut storage = Vec::new();
    let mut builder = build::DevicePathBuilder::with_vec(&mut storage);
    for node in base.node_iter() {
        builder = builder.push(&node).map_err(|_| uefi::Error::from(Status::OUT_OF_RESOURCES))?;
    }
    let full = builder.push(&build::media::FilePath { path_name: &name }).and_then(|b| b.finalize()).map_err(|_| uefi::Error::from(Status::OUT_OF_RESOURCES))?;
    let image = boot::load_image(boot::image_handle(), LoadImageSource::FromDevicePath { device_path: full, boot_policy: uefi::proto::BootPolicy::ExactMatch })?;
    drop(base);
    if !options.is_empty() {
        let mut loaded = boot::open_protocol_exclusive::<LoadedImage>(image)?;
        // the bytes outlive the program: they are the caller's, and it waits for the program
        unsafe { loaded.set_load_options(options.as_ptr(), options.len() as u32) };
    }
    boot::start_image(image)
}

fn now() -> Option<u64> {
    // seconds that only need to be right relative to a minute ago
    let t = runtime::get_time().ok()?;
    let seconds = ((((t.year() as u64 * 12 + t.month() as u64) * 31 + t.day() as u64) * 24 + t.hour() as u64) * 60 + t.minute() as u64) * 60 + t.second() as u64;
    usable_clock(t.year(), t.month(), seconds)
}

fn last_attempt() -> Option<Attempt> {
    Attempt::read(&variable(cstr16!("AnathemaStart"), &OURS)?)
}

/// Remembers an attempt, or with None forgets it. False when the firmware would not keep it.
fn remember(a: Option<Attempt>) -> bool {
    match a {
        Some(a) => runtime::set_variable(cstr16!("AnathemaStart"), &OURS, KEPT, &a.bytes()).is_ok(),
        None => {
            let _ = runtime::delete_variable(cstr16!("AnathemaStart"), &OURS);
            true
        }
    }
}

/// The high half of the monotonic counter: the firmware raises it at each reset. Reading it does not.
fn boot_count() -> Option<u32> {
    boot::get_next_monotonic_count().ok().map(|v| (v >> 32) as u32)
}

/// Whether the installer asked for one start of macOS ("Start macOS once, now"). Asked for once: the request is gone
/// before it is followed, and one that cannot be removed is not followed.
fn macos_once() -> bool {
    let name = cstr16!("AnathemaOnce");
    variable(name, &OURS).is_some() && runtime::delete_variable(name, &OURS).is_ok() && variable(name, &OURS).is_none()
}

// ---- what the app asked for, and what the PC does by itself ----------------------------------------------------------

/// Sets these lines in start.cfg, only where the file is one sector already: then it is written over in place, and a
/// power cut leaves the old file or the new one. False: nothing is to be taken as changed.
fn save(device: Handle, text: &mut String, lines: &[(&str, Option<&str>)]) -> bool {
    if text.len() != startcfg::LEN {
        return false;
    }
    let Some(new) = startcfg::changed(text, lines) else { return false };
    if new == *text {
        return true;
    }
    let write = || {
        let mut fs = boot::open_protocol_exclusive::<SimpleFileSystem>(device).ok()?;
        let mut root = fs.open_volume().ok()?;
        let name = CString16::try_from(SETTINGS).ok()?;
        let mut file = root.open(&name, FileMode::ReadWrite, FileAttribute::empty()).ok()?.into_regular_file()?;
        file.write(new.as_bytes()).ok()?;
        file.flush().ok()
    };
    let done = write().is_some() && read(device, SETTINGS, 2048).as_deref() == Some(new.as_bytes());
    if done {
        *text = new;
    }
    done
}

fn global_words(name: &uefi::CStr16) -> Vec<u16> {
    words(&variable(name, &VariableVendor::GLOBAL_VARIABLE).unwrap_or_default())
}

/// Whether a boot entry starts this menu from the partition we are on.
fn starts_us(n: u16, own: [u8; 16]) -> bool {
    variable(&boot_name(n), &VariableVendor::GLOBAL_VARIABLE).is_some_and(|v| entry_starts(&v, &own, startcfg::MENU_PATH))
}

/// The loader asks for one start of this menu after macOS. A PC that still has that request when the menu runs did not
/// take it away: it goes now, and where it can't, false, and it is never asked for again.
fn clear_our_next(own: [u8; 16]) -> bool {
    let global = &VariableVendor::GLOBAL_VARIABLE;
    let ours = || global_words(cstr16!("BootNext")).first().is_some_and(|n| starts_us(*n, own));
    if !ours() {
        return true;
    }
    let _ = runtime::delete_variable(cstr16!("BootNext"), global);
    !ours()
}

/// The order for what was wanted, read back; where the PC did not keep exactly that, the old one again.
fn set_order(wanted: Choice, own: [u8; 16], other: u16) -> bool {
    let order = global_words(cstr16!("BootOrder"));
    let Some(ours) = find_entry(&order, &entry_numbers(), |n| starts_us(n, own)) else { return false };
    if order.is_empty() {
        return false;
    }
    let new = startcfg::order_for(&order, ours, other, wanted);
    let write = |o: &[u16]| {
        let bytes: Vec<u8> = o.iter().flat_map(|n| n.to_le_bytes()).collect();
        let _ = runtime::set_variable(cstr16!("BootOrder"), &VariableVendor::GLOBAL_VARIABLE, KEPT, &bytes);
    };
    if new != order {
        write(&new);
    }
    let kept = global_words(cstr16!("BootOrder")) == new;
    if !kept {
        write(&order);
    }
    kept
}

/// Applies a wanted choice. The request goes first, so that it is never tried twice.
fn apply_want(device: Handle, text: &mut String, cfg: &Cfg, wanted: Choice, own: Option<[u8; 16]>, other: Option<u16>) {
    let was = if cfg.macos_first { "macos" } else { "other" };
    let default = match wanted {
        Choice::Ask => was,
        c => c.word(),
    };
    let ask = if wanted == Choice::Ask { "1" } else { "0" };
    if !save(device, text, &[("want", None), ("refused", None), ("default", Some(default)), ("ask", Some(ask))]) {
        return;
    }
    if !own.zip(other).is_some_and(|(own, other)| set_order(wanted, own, other)) {
        let ask = if cfg.ask { "1" } else { "0" };
        save(device, text, &[("default", Some(was)), ("ask", Some(ask)), ("refused", Some("1"))]);
    }
}

/// Writes down what the PC does by itself now, for the app to show.
fn note_starts(device: Handle, text: &mut String, cfg: &Cfg, own: [u8; 16]) {
    let first = global_words(cstr16!("BootOrder")).into_iter().find_map(|n| variable(&boot_name(n), &VariableVendor::GLOBAL_VARIABLE).filter(|v| entry_active(v)));
    let ours = first.as_ref().is_some_and(|v| entry_starts(v, &own, startcfg::MENU_PATH));
    let other = first.as_ref().is_some_and(|v| entry_starts(v, &cfg.partition, &cfg.path));
    let starts = startcfg::starts(ours, other, cfg);
    if starts != cfg.starts {
        save(device, text, &[("starts", starts.map(Choice::word))]);
    }
}

/// Whether macOS was shut down just now: it ends in a reset, and the loader then turns the PC off.
fn shut_down() -> bool {
    // SAFETY: plain RAM on every PC the loader runs on, which reads it at each start
    unsafe {
        let at = startcfg::LOG_AREA_PA as *const u8;
        core::ptr::read_volatile(at.cast::<[u8; 8]>()) == *startcfg::LOG_AREA_MAGIC && core::ptr::read_volatile(at.add(startcfg::HDR_HALT as usize)) == 1
    }
}

/// A moment in which any key means "show me the menu" instead of what was asked for in the app.
fn key_pressed_within(screen: &mut Screen, what: &str) -> bool {
    screen.show(&[(what.into(), false), ("Press any key for the menu.".into(), false)]);
    for _ in 0..30 {
        if key().is_some() {
            return true;
        }
        boot::stall(Duration::from_millis(100));
    }
    false
}

// ---- drawing: our own letters, scaled to the screen ------------------------------------------------------------------

/// The lines as the firmware's own text. A console that is not there or reports an error (no display, a serial line that
/// nobody reads) must not stop the menu: `println!` would panic, and that switches the PC off.
fn print(lines: &[(String, bool)]) {
    if uefi::table::system_table_raw().is_none_or(|st| unsafe { st.as_ref() }.stdout.is_null()) {
        return;
    }
    uefi::system::with_stdout(|o| {
        let _ = o.clear();
        for (text, chosen) in lines {
            if writeln!(o, "{}{}", if *chosen { "> " } else { "  " }, text).is_err() {
                return;
            }
        }
    });
}

struct Screen {
    gop: Option<boot::ScopedProtocol<GraphicsOutput>>,
}

impl Screen {
    fn open() -> Screen {
        // Not exclusively: that takes the screen away from the firmware's own text console, for the program started from
        // here too. On a real PC the console then reports an error for every line, and the loader died of its first one
        let gop = boot::get_handle_for_protocol::<GraphicsOutput>().ok().and_then(|handle| {
            let params = OpenProtocolParams { handle, agent: boot::image_handle(), controller: None };
            // the screen is only drawn to; it goes away only with the PC
            unsafe { boot::open_protocol::<GraphicsOutput>(params, OpenProtocolAttributes::GetProtocol) }.ok()
        });
        Screen { gop }
    }

    /// The sizes the firmware can draw in the pixel format it uses now, and the current one.
    fn modes(&self) -> (Vec<(usize, usize)>, (usize, usize)) {
        let Some(gop) = self.gop.as_ref() else { return (Vec::new(), (0, 0)) };
        let cur = gop.current_mode_info();
        let all = gop.modes().filter(|m| m.info().pixel_format() == cur.pixel_format()).map(|m| m.info().resolution()).collect();
        (all, cur.resolution())
    }

    fn set_size(&mut self, size: (usize, usize)) -> bool {
        let Some(gop) = self.gop.as_mut() else { return false };
        let format = gop.current_mode_info().pixel_format();
        let mode = gop.modes().find(|m| m.info().resolution() == size && m.info().pixel_format() == format);
        mode.is_some_and(|m| gop.set_mode(&m).is_ok())
    }

    /// Lines of text in the middle of the screen; the chosen one is shown dark on light.
    fn show(&mut self, lines: &[(String, bool)]) {
        let Some(gop) = self.gop.as_mut() else {
            // no picture: the firmware's own text is better than nothing
            print(lines);
            return;
        };
        let (width, height) = gop.current_mode_info().resolution();
        // no line is cut at the right edge, whatever the screen and the drive's name
        let lines: Vec<(String, bool)> = lines.iter().flat_map(|(text, chosen)| wrap(text).into_iter().map(|l| (l, *chosen))).collect();
        let widest = lines.iter().map(|l| l.0.len() + 4).max().unwrap_or(1) * W;
        // about the same share of the screen at every size, and never wider than it
        let scale = (height / 540).min(width / widest.max(1)).max(1);
        let _ = gop.blt(BltOp::VideoFill { color: BltPixel::new(17, 17, 17), dest: (0, 0), dims: (width, height) });
        // closer together where a small screen has many
        let row = (H * scale * 3 / 2).min(height / lines.len().max(1)).max(H * scale);
        let top = height.saturating_sub(row * lines.len()) / 2;
        for (i, (text, chosen)) in lines.iter().enumerate() {
            if text.is_empty() {
                continue;
            }
            let text: String = text.chars().take(width / (W * scale)).collect();
            let (w, h) = ((text.len() + 4) * W * scale, H * scale);
            let w = w.min(width);
            let (fg, bg) = if *chosen { (BltPixel::new(17, 17, 17), BltPixel::new(235, 235, 235)) } else { (BltPixel::new(235, 235, 235), BltPixel::new(17, 17, 17)) };
            let mut px = vec![bg; w * h];
            for (k, c) in text.chars().enumerate() {
                let g = &GLYPHS[(c as usize).checked_sub(32).filter(|i| *i < 95).unwrap_or(31)];
                for y in 0..h {
                    for x in 0..W * scale {
                        if g[y / scale] >> (x / scale) & 1 != 0 {
                            let at = y * w + (k + 2) * W * scale + x;
                            if (k + 2) * W * scale + x < w {
                                px[at] = fg;
                            }
                        }
                    }
                }
            }
            let _ = gop.blt(BltOp::BufferToVideo { buffer: &px, src: BltRegion::Full, dest: (width.saturating_sub(w) / 2, top + i * row), dims: (w, h) });
        }
    }
}

enum Pressed {
    Up,
    Down,
    Enter,
    Number(usize),
    Other,
}

fn key() -> Option<Pressed> {
    // a PC with no keyboard may have no console to read from at all
    if uefi::table::system_table_raw().is_none_or(|st| unsafe { st.as_ref() }.stdin.is_null()) {
        return None;
    }
    let k = uefi::system::with_stdin(|i| i.read_key().ok().flatten())?;
    Some(match k {
        Key::Special(ScanCode::UP) => Pressed::Up,
        Key::Special(ScanCode::DOWN) => Pressed::Down,
        Key::Printable(c) => match char::from(c) {
            '\r' => Pressed::Enter,
            d @ '1'..='9' => Pressed::Number(d as usize - '1' as usize),
            _ => Pressed::Other,
        },
        _ => Pressed::Other,
    })
}

/// Keys pressed before a question are no answer to it.
fn forget_keys() {
    for _ in 0..32 {
        if key().is_none() {
            break;
        }
    }
}

/// Shows the size and asks whether it can be read. No answer is "no": the screen may be showing nothing.
fn can_be_read(screen: &mut Screen, size: (usize, usize)) -> bool {
    let (_, was) = screen.modes();
    if !screen.set_size(size) {
        screen.set_size(was);
        return false;
    }
    boot::stall(Duration::from_secs(1));
    forget_keys();
    let mut answer = false;
    'wait: for left in (1..=15).rev() {
        screen.show(&[
            ("Can you read this?".into(), false),
            (String::new(), false),
            (format!("Press Enter to keep {} x {}.", size.0, size.1), false),
            (format!("It goes back in {left} seconds."), false),
        ]);
        for _ in 0..10 {
            match key() {
                Some(Pressed::Enter) => {
                    answer = true;
                    break 'wait;
                }
                Some(_) => break 'wait,
                None => boot::stall(Duration::from_millis(100)),
            }
        }
    }
    screen.set_size(was);
    answer
}

/// The list of sizes. What it chooses is kept in `xgop` on our partition, which the loader follows.
fn choose_size(screen: &mut Screen, own: Handle) {
    let offered = sizes(&screen.modes().0);
    let mut note = "";
    let mut at = None;
    loop {
        let before = read(own, XGOP, 64).unwrap_or_default();
        let kept = core::str::from_utf8(&before).ok().and_then(parse_size);
        let chosen_now = |i: usize| if i == 0 { before.is_empty() } else { kept == Some(offered[i - 1]) };
        let count = offered.len() + 2;
        let mut here = at.unwrap_or_else(|| (0..count - 1).find(|i| chosen_now(*i)).unwrap_or(0));
        let mut lines: Vec<(String, bool)> = vec![("Screen size for macOS".into(), false), (note.into(), false)];
        for i in 0..count {
            let text = match i {
                0 => "Automatic".into(),
                _ if i <= offered.len() => format!("{} x {}", offered[i - 1].0, offered[i - 1].1),
                _ => "Go back".into(),
            };
            let now = if i < count - 1 && chosen_now(i) { "  (now)" } else { "" };
            lines.push((format!("{}  {}{}", i + 1, text, now), i == here));
        }
        screen.show(&lines);
        let pressed = loop {
            match key() {
                Some(p) => break p,
                None => boot::stall(Duration::from_millis(100)),
            }
        };
        match pressed {
            Pressed::Up => here = here.saturating_sub(1),
            Pressed::Down => here = (here + 1).min(count - 1),
            Pressed::Number(n) if n < count => here = n,
            _ => {}
        }
        at = Some(here);
        if !matches!(pressed, Pressed::Enter | Pressed::Number(_)) {
            continue;
        }
        if here == count - 1 {
            return;
        }
        if here == 0 {
            if put(own, XGOP, None) {
                set_size_trial(None);
                return;
            }
            note = "That could not be saved.";
        } else if can_be_read(screen, offered[here - 1]) {
            let (w, h) = offered[here - 1];
            // a choice that was never proven is not what to go back to
            let before = size_trial().map_or(before.clone(), |t| t.before);
            set_size_trial(Some(&Trial { started: 0, before }));
            if put(own, XGOP, Some(format!("{w}x{h}\n").as_bytes())) {
                return;
            }
            note = "That could not be saved.";
        } else {
            note = "The screen size was not changed.";
        }
    }
}

/// Whether OpenCore is running and started us: the program that loaded us is OpenCore's, or OpenCore has left its
/// variables for this start (volatile ones: a kept copy from another start says nothing).
fn under_opencore() -> bool {
    // the parent is the second field of the protocol (after the revision, at offset 8); the crate does not give it out
    let parent: Option<Handle> = boot::open_protocol_exclusive::<LoadedImage>(boot::image_handle()).ok().and_then(|l| unsafe { *(core::ptr::from_ref::<LoadedImage>(&l).cast::<u8>().add(8).cast::<Option<Handle>>()) });
    let by_parent = parent.and_then(|p| boot::open_protocol_exclusive::<LoadedImage>(p).ok()).is_some_and(|l| {
        l.file_path().is_some_and(|path| {
            let mut name = String::new();
            for n in path.node_iter().filter(|n| n.device_type() == DeviceType::MEDIA && n.sub_type() == DeviceSubType::MEDIA_FILE_PATH) {
                name.extend(n.data().chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).take_while(|u| *u != 0).filter_map(|u| char::from_u32(u.into())));
            }
            is_opencore(&name)
        })
    });
    let by_variable = [cstr16!("opencore-version"), cstr16!("boot-path")].iter().any(|name| {
        let mut buf = [0u8; 1024];
        runtime::get_variable(name, &OPENCORE, &mut buf).is_ok_and(|(_, attr)| !attr.contains(VariableAttributes::NON_VOLATILE))
    });
    by_parent || by_variable
}

/// The firmware would not let the program start: what it answers under Secure Boot.
fn refused(status: Status) -> bool {
    status == Status::SECURITY_VIOLATION || status == Status::ACCESS_DENIED
}

pub fn run() -> Status {
    // the installer knows the program as the menu by this text, so it has to stay in it; the update helper knows by
    // the other that it follows the app's requests
    core::hint::black_box(MARKER);
    core::hint::black_box(startcfg::MENU_KNOWS);
    // OpenCore decides what starts, and asking the firmware to restart into it only comes back here. "Not found" makes
    // it go on to its own choice or its picker; "success" would start us again for ever with the picker off
    if under_opencore() {
        return Status::NOT_FOUND;
    }
    // the input is not reset: a key pressed while the firmware was starting counts
    let _ = boot::set_watchdog_timer(0, 0x10000, None);
    let own = boot::open_protocol_exclusive::<LoadedImage>(boot::image_handle()).ok().and_then(|l| l.device());
    let mut text = own.and_then(|d| read(d, SETTINGS, 2048)).and_then(|b| String::from_utf8(b).ok());
    let own_partition = own.and_then(|d| boot::open_protocol_exclusive::<DevicePath>(d).ok()).and_then(|p| partition_signature(&p));
    let mut settings = text.as_deref().and_then(parse);
    let cfg = text.as_deref().and_then(startcfg::read);
    // first of all: the request for this start must not stay for a later one
    let stuck = own_partition.is_some_and(|p| !clear_our_next(p)) || variable(cstr16!("AnathemaNoNext"), &OURS).is_some();
    if stuck {
        let _ = runtime::set_variable(cstr16!("AnathemaNoNext"), &OURS, KEPT, &[1]);
        if let (Some(d), Some(t)) = (own, text.as_mut()) {
            save(d, t, &[("next", Some("off"))]);
        }
    }
    let cfg = cfg.filter(|c| !c.off && !stuck);
    let unread = text.as_deref().and_then(parse_unread);
    let macos = |screen: &mut Screen| {
        screen.show(&[("Starting macOS".into(), false)]);
        match own {
            Some(d) => {
                let newer = read(d, FALLBACK, 4 << 20).is_some_and(|b| is_loader(&b));
                start_file(d, if newer { FALLBACK } else { LOADER }, &[]).err().map(|e| e.status())
            }
            None => Some(Status::NOT_FOUND),
        }
    };
    // before the screen is taken: this can bring a display and a keyboard too
    connect_all();
    let mut screen = Screen::open();
    // the other system, if its file is where the settings say
    let other_volume = settings.as_ref().and_then(|s| wait_for(|| volume(s.partition, &s.path)));
    let found = settings.clone();
    let other = found.as_ref().filter(|_| other_volume.is_some());
    // is the other drive in this PC at all (a stick that was taken out is not), and can it be read? One that is there
    // without the file is Here
    let drive = match (&settings, &unread) {
        (Some(s), _) if other.is_none() => {
            let part = partition_here(s.partition);
            meant(true, &[], false, part, &if part { vec![] } else { other_drives(own) })
        }
        (None, Some(u)) => {
            let look = || {
                let part = u.seen.iter().any(|p| partition_here(*p));
                meant(!u.seen.is_empty(), &u.sizes, u.old, part, &if part { vec![] } else { other_drives(own) })
            };
            // a drive that fails now failed before connect_all() and after it: it is not read again and again
            let mut now = Meant::Gone;
            let _ = wait_for(|| {
                let before = core::mem::replace(&mut now, look());
                (now == Meant::Here || now == Meant::Unreadable && before == now).then_some(())
            });
            now
        }
        _ => Meant::Here,
    };
    let alone = only_macos(drive, settings.is_some());
    let mut note = String::new();
    let missing = match (&settings, &unread) {
        (Some(s), _) if other.is_none() => Some(&s.name),
        (None, Some(u)) if drive == Meant::Gone => Some(&u.on),
        _ => None,
    };
    if let Some(name) = missing {
        let next = if drive == Meant::Unreadable { "A drive in this PC could not be read." } else { "Check that its drive is plugged in." };
        note = format!("{name} was not found.\n{next}");
    } else if settings.is_none() && unread.is_none() {
        // the installer puts this menu only where another system is, and always with settings: none, or an empty file,
        // is damage. Starting macOS would be a choice nobody made
        note = "The start-up settings could not be read.\nRun the Anathema installer again to set them.".into();
    }
    // OpenCore is never started from here: it cannot be started twice, and stops the PC when it is
    let direct_ok = settings.as_ref().is_some_and(|s| !is_opencore(&s.path));
    let entry = other.and_then(|s| entry_for(s).or_else(|| make_entry(s, other_volume?)));
    let mut items: Vec<Item> = vec![];
    if entry.is_some() {
        items.push(Item::Other);
    }
    items.push(Item::MacOs);
    if own.is_some() && sizes(&screen.modes().0).len() > 1 {
        items.push(Item::Size);
    }
    // what the app asked for. A request is gone from the file before it is followed, and one that can't be taken out is
    // not followed
    let (mut once, mut asks) = (None, false);
    if let (Some(d), Some(t), Some(mut c)) = (own, text.as_mut(), cfg) {
        if c.once.is_some() && save(d, t, &[("once", None)]) {
            once = c.once;
        }
        if let Some(wanted) = c.want {
            apply_want(d, t, &c, wanted, own_partition, entry);
            c = startcfg::read(t).unwrap_or(c);
        }
        if let Some(p) = own_partition {
            note_starts(d, t, &c, p);
        }
        asks = c.ask;
        settings = parse(t);
    }
    let shut_down = text.as_deref().and_then(startcfg::read).is_some_and(|c| !c.off) && !stuck && shut_down();
    let once_macos = macos_once();
    let macos_first = once_macos | settings.as_ref().is_some_and(|s| s.macos_first) | unread.as_ref().is_some_and(|u| u.macos);
    let place = |items: &[Item], i: Item| items.iter().position(|x| *x == i);
    // did we come straight back from asking for the other system?
    let previous = last_attempt();
    let next = variable(cstr16!("BootNext"), &VariableVendor::GLOBAL_VARIABLE).and_then(|v| Some(u16::from_le_bytes(v.get(..2)?.try_into().ok()?)));
    let sight = Seen { boot_next: next, boot: boot_count(), now: now() };
    let mut counts = counted(previous, &sight);
    let quick = quick_now(previous, sight.now);
    if previous.is_some_and(|a| next == Some(a.entry)) {
        // the firmware passed over it: it must not stay for some later start
        let _ = runtime::delete_variable(cstr16!("BootNext"), &VariableVendor::GLOBAL_VARIABLE);
    }
    // (kept without a clock: it counts the restarts made blind)
    if previous.is_some() && counts == (0, 0) && quick == 0 && moved(previous, sight.now) {
        remember(None);
    }
    // where macOS is the default the first return says it: a person asked for the other system a moment ago
    let stop = entry.is_some() && if macos_first { counts.0 > 0 } else { looping(counts, previous.map_or(0, |a| a.blind)) || quick >= QUICK_LIMIT };
    // kept for good: a PC that did not restart into the other system once is one where the other way is needed
    let known = variable(cstr16!("AnathemaCameBack"), &OURS).is_some();
    let came_back = stop || counts.0 > 0 || known;
    // written once: it is the PC's flash memory, and this runs at every start
    if came_back && !known {
        let _ = runtime::set_variable(cstr16!("AnathemaCameBack"), &OURS, KEPT, &[1]);
    }
    // this way needs nothing from the firmware
    let direct = other.is_some() && direct_ok;
    if direct && offers_direct(entry.is_some(), came_back) {
        items.push(Item::Direct);
    }
    // never "without restarting": a person who just presses Enter must not get that. The first line is never it
    let mut at = if macos_first { place(&items, Item::MacOs) } else { place(&items, Item::Other) }.unwrap_or(0);
    if stop {
        note = "This PC does not restart into the other system by itself.".into();
        // the usual way again: on a PC where that only comes back here, the list names the other
        at = place(&items, Item::Other).unwrap_or(0);
    } else if other.is_some() && entry.is_none() && note.is_empty() {
        let next = if direct_ok { "It can still be started without restarting." } else { "Choose it in the PC's boot menu." };
        note = format!("This PC can't restart into {}.\n{next}", settings.as_ref().map(|s| s.name.as_str()).unwrap_or_default());
    }
    // a size somebody chose, after which macOS did not get far, goes
    if let (Some(d), Some(t)) = (own, size_trial()) {
        match t.judge(now()) {
            Verdict::Failed => {
                if put(d, XGOP, (!t.before.is_empty()).then_some(&t.before[..])) {
                    set_size_trial(None);
                    note = "macOS did not get far last time.\nThe screen size is as it was before.".into();
                }
            }
            Verdict::Good => set_size_trial(None),
            Verdict::NotStartedYet => {}
        }
    }
    // a countdown only to what was chosen
    let other_ready = note.is_empty() && items[at] == Item::Other;
    let waits = asks && !once_macos && !alone;
    let mut left = (!waits && counts_down(settings.is_some() || unread.is_some(), macos_first, other_ready, alone, stop)).then_some(SECONDS * 10);
    // where it asks and macOS is the only thing to start, restarting is the way to the PC's boot menu
    if !note.is_empty() || unread.as_ref().is_some_and(|u| !u.macos) {
        items.push(Item::Restart);
    }
    let name = settings.as_ref().map(|s| s.name.clone()).unwrap_or_default();
    // after a shutdown nothing is chosen: on to the loader, which turns the PC off
    if shut_down {
        remember(None);
        if let Some(status) = macos(&mut screen) {
            note = not_started("macOS", true, refused(status));
        }
    }
    // asked for in the app a moment ago: no countdown, but a key still brings the menu
    let mut asked_for = match once.filter(|_| !shut_down && !stop) {
        Some(Choice::MacOs) => Some((Item::MacOs, String::from("Starting macOS"))),
        Some(Choice::Other) if other.is_some() && entry.is_some() => Some((Item::Other, format!("Restarting into {}", short(&name)))),
        _ => None,
    };
    if asked_for.as_ref().is_some_and(|(_, what)| key_pressed_within(&mut screen, what)) {
        (asked_for, left) = (None, None);
    }
    loop {
        let mut lines: Vec<(String, bool)> = vec![];
        match left {
            Some(t) => lines.push((format!("Starting {} in {}", short(&label(items[at], &name)), t.div_ceil(10)), false)),
            None => lines.push(("Which system should start?".into(), false)),
        }
        for l in note.lines() {
            lines.push((l.into(), false));
        }
        if let Some(u) = unread.as_ref().filter(|_| drive != Meant::Gone) {
            // two short lines: they must fit a small screen
            let bad = drive == Meant::Unreadable;
            lines.push((format!("{}: {}", u.on, if u.old && !bad { "an older system." } else { "could not be read." }), false));
            lines.push((if bad { "macOS starts without it." } else { "Its system is in the PC's boot menu." }.into(), false));
        }
        lines.push((String::new(), false));
        for (i, item) in items.iter().enumerate() {
            lines.push((format!("{}  {}", i + 1, label(*item, &name)), i == at));
        }
        lines.push((String::new(), false));
        lines.push(("Arrows and Enter, or the number".into(), false));
        // always the same number of lines, so that the list does not move under the person's eyes
        if other.is_some() {
            let windows = settings.as_ref().is_some_and(|s| is_windows(&s.path));
            lines.extend(help(items.get(at).copied().unwrap_or(Item::MacOs), windows).map(|l| (l.into(), false)));
        }
        let mut chosen = asked_for.take().map(|(item, _)| item);
        if chosen.is_none() {
            screen.show(&lines);
        }
        let mut redraw = false;
        // by a key, and not by the countdown running out
        let mut by_hand = false;
        while !redraw && chosen.is_none() {
            match key() {
                Some(p) => {
                    by_hand = true;
                    left = None;
                    redraw = true;
                    match p {
                        Pressed::Up => at = at.saturating_sub(1),
                        Pressed::Down => at = (at + 1).min(items.len() - 1),
                        Pressed::Enter => chosen = Some(items[at]),
                        Pressed::Number(n) if n < items.len() => chosen = Some(items[n]),
                        _ => {}
                    }
                }
                None => {
                    boot::stall(Duration::from_millis(100));
                    if let Some(t) = left.as_mut() {
                        *t -= 1;
                        if *t == 0 {
                            chosen = Some(items[at]);
                        } else {
                            redraw = *t % 10 == 0;
                        }
                    }
                }
            }
        }
        let Some(choice) = chosen else { continue };
        left = None;
        match choice {
            Item::Restart => runtime::reset(ResetType::COLD, Status::SUCCESS, None),
            Item::Size => {
                if let Some(d) = own {
                    choose_size(&mut screen, d);
                }
            }
            Item::MacOs => {
                remember(None);
                if let (Some(t), Some(at)) = (size_trial(), now()) {
                    set_size_trial(Some(&Trial { started: at, ..t }));
                }
                if let Some(status) = macos(&mut screen) {
                    note = not_started("macOS", true, refused(status));
                    if !items.contains(&Item::Restart) {
                        items.push(Item::Restart);
                    }
                }
            }
            Item::Other => {
                // the guard is written first: without it a firmware that ignores BootNext would loop. Chosen from the
                // notice that it keeps coming back, it is one new attempt, and the count starts again
                if stop {
                    counts = (0, 0);
                }
                let at = now();
                let blind = blind_after(if stop { None } else { previous }, at);
                // somebody choosing starts the count of quick starts again
                let quick = if stop || by_hand { 0 } else { quick };
                let asked = entry.map(|n| Attempt { returns: counts.0, unsure: counts.1, entry: n, blind, quick, boot: boot_count(), at });
                if asked.is_some_and(|a| remember(Some(a)) && runtime::set_variable(cstr16!("BootNext"), &VariableVendor::GLOBAL_VARIABLE, KEPT, &a.entry.to_le_bytes()).is_ok()) {
                    // with the drive's name, so that a wrong one is recognised, and long enough to be read
                    screen.show(&[(format!("Restarting into {name}..."), false), ("This is normal.".into(), false)]);
                    boot::stall(Duration::from_secs(3));
                    runtime::reset(ResetType::COLD, Status::SUCCESS, None);
                }
                note = "This PC did not take the request to restart.\nChoose another line.".into();
                if direct && !items.contains(&Item::Direct) {
                    items.push(Item::Direct);
                }
            }
            Item::Direct => {
                if settings.as_ref().is_some_and(|s| is_windows(&s.path)) && bitlocker_here() && !has_recovery_key(&mut screen) {
                    continue;
                }
                remember(None);
                screen.show(&[(format!("Starting {}", short(&name)), false)]);
                let path = settings.as_ref().map(|s| s.path.clone()).unwrap_or_default();
                if let Some(v) = settings.as_ref().and_then(|s| volume(s.partition, &s.path)) {
                    let own = entry.and_then(|n| variable(&boot_name(n), &VariableVendor::GLOBAL_VARIABLE)).unwrap_or_default();
                    if let Err(e) = start_file(v, &path, entry_options(&own)) {
                        note = not_started(short(&name), false, refused(e.status()));
                    }
                }
            }
        }
    }
}
