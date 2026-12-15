use std::fs;
use std::process::Command;

fn le32(out: &mut [u8], at: usize, value: u32) {
    out[at..at + 4].copy_from_slice(&value.to_le_bytes());
}

fn be32(out: &mut [u8], at: usize, value: u32) {
    out[at..at + 4].copy_from_slice(&value.to_be_bytes());
}

#[test]
fn dumps_signature_metadata_from_thin_x86_64() {
    let xml = b"<?xml version=\"1.0\"?><plist version=\"1.0\"><dict><key>fixture</key><true/></dict></plist>";
    let blob_size = 20 + 8 + xml.len();
    let mut file = vec![0; 48 + blob_size];
    le32(&mut file, 0, 0xfeed_facf);
    le32(&mut file, 4, 0x0100_0007);
    le32(&mut file, 12, 2);
    le32(&mut file, 16, 1);
    le32(&mut file, 20, 16);
    le32(&mut file, 32, 0x1d);
    le32(&mut file, 36, 16);
    le32(&mut file, 40, 48);
    le32(&mut file, 44, blob_size as u32);
    let blob = &mut file[48..];
    be32(blob, 0, 0xfade_0cc0);
    be32(blob, 4, blob_size as u32);
    be32(blob, 8, 1);
    be32(blob, 12, 5);
    be32(blob, 16, 20);
    be32(blob, 20, 0xfade_7171);
    be32(blob, 24, (8 + xml.len()) as u32);
    blob[28..].copy_from_slice(xml);

    let path = std::env::temp_dir().join(format!("m27aot-signature-fixture-{}", std::process::id()));
    fs::write(&path, file).unwrap();
    let run = |arg| Command::new(env!("CARGO_BIN_EXE_m27aot")).arg(arg).arg(&path).output().unwrap();
    let result = run("--dump-ents");
    let cfg = run("--dump-resolved");
    fs::remove_file(&path).unwrap();
    assert!(result.status.success(), "{:?}", result.stderr);
    assert_eq!(result.stdout, xml);
    assert!(!cfg.status.success());
    assert!(String::from_utf8_lossy(&cfg.stderr).contains("not arm64"));
}
