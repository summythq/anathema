//! Apple's Set OS protocol: set the advertised OS before ExitBootServices.
//!
//! Upstream Linux does this for MacBookPro16,1 and other T2 Macs. Without it,
//! Apple firmware can fail to complete the boot-services handoff. The protocol
//! only exists on Apple firmware, so non-Apple machines are unaffected.
use uefi::{boot, proto::unsafe_protocol, Status};

#[repr(C)]
#[unsafe_protocol("c5c5da95-7d5c-45e6-b2f1-3fd52bb10077")]
struct AppleSetOs {
    version: usize,
    set_os_version: Option<unsafe extern "efiapi" fn(*const u8) -> Status>,
    set_os_vendor: Option<unsafe extern "efiapi" fn(*const u8) -> Status>,
}

pub(crate) fn set_os() {
    let Ok(handle) = boot::get_handle_for_protocol::<AppleSetOs>() else {
        return;
    };
    let params = boot::OpenProtocolParams {
        handle,
        agent: boot::image_handle(),
        controller: None,
    };
    let Ok(protocol) = (unsafe {
        boot::open_protocol::<AppleSetOs>(params, boot::OpenProtocolAttributes::GetProtocol)
    }) else {
        return;
    };
    if protocol.version >= 2 {
        if let Some(call) = protocol.set_os_vendor {
            let _ = unsafe { call(c"Apple Inc.".as_ptr().cast()) };
        }
    }
    if protocol.version > 0 {
        if let Some(call) = protocol.set_os_version {
            let _ = unsafe { call(c"Mac OS X 10.9".as_ptr().cast()) };
        }
    }
}
