// The actual layout depends on every selected kext. Exercise the same loader
// entry points against locally built collections without saving patched bytes.
use anathema_xboot::boot_data::{amfi_pairing, sandbox_pairing};
use anathema_xboot::macho::{parse_xkc_header, sandbox_tables_va};
use anathema_xboot::patches::patch_xhci_registers;
use std::{env, fs};

#[test]
#[ignore = "needs P1_XKC paths and the matching P1_XCP3 file from a 26C60 build"]
fn p1_collection_layouts() {
    let cp3 = fs::read(env::var_os("P1_XCP3").expect("set P1_XCP3")).unwrap();
    let paths = env::var_os("P1_XKC").expect("set P1_XKC");
    for path in env::split_paths(&paths) {
        eprintln!("checking {}", path.display());
        let mut kc = fs::read(path).unwrap();
        let header = parse_xkc_header(&kc).expect("invalid xkc header");
        assert_eq!(header.blob_len, kc.len() as u64 - 64);
        assert!(header.plist_off >= header.kext_bytes && header.plist_len > 0);
        let plist_end = header.plist_off.checked_add(header.plist_len).unwrap();
        assert!(plist_end <= sandbox_tables_va(&kc) - header.base_va);
        amfi_pairing(&kc, true).unwrap();
        sandbox_pairing(&kc, true, &cp3).unwrap();
        assert_eq!(patch_xhci_registers(&mut kc), (14, 17));
        let once = kc.clone();
        assert_eq!(patch_xhci_registers(&mut kc), (0, 0));
        assert!(kc == once, "second pass changed the collection");
    }
}
