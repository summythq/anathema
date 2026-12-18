//! Needs a raw Rosetta cryptex APFS image: M27_ROSETTA_DMG=/path/rosetta.dmg cargo test --release -- --ignored

use anathema_media::m27::{extract, ExtractOpts};

#[test]
#[ignore]
fn extracts_rosetta_cryptex() {
    let dmg = std::env::var("M27_ROSETTA_DMG").expect("set M27_ROSETTA_DMG to a raw APFS image");
    let out = std::env::temp_dir().join(format!("m27-extract-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&out);
    let opts = ExtractOpts { part_as: Some("cryptex-rosetta".into()), ..Default::default() };
    extract(&dmg, &out, &opts).unwrap();
    assert!(out.join("cryptex-rosetta/System/Library/dyld/dyld_shared_cache_x86_64").exists());
    let tsv = std::fs::read_to_string(out.join("cryptex-rosetta.tsv")).unwrap();
    assert!(tsv.lines().count() > 1000);
    let _ = std::fs::remove_dir_all(&out);
}
