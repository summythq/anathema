//! Installed as an integration test in the pinned beta1 core checkout.
#[path = "../src/bootlog.rs"]
mod bootlog;
use std::{env, fs, path::PathBuf};

#[test]
fn guest_files_and_manifest() {
    let tree = env::temp_dir().join(format!("bootlog-fixture-{}", std::process::id()));
    fs::create_dir(&tree).unwrap();
    let sys = tree.join("System/Library/CoreServices");
    fs::create_dir_all(&sys).unwrap();
    let mut version = plist::Dictionary::new();
    version.insert("ProductBuildVersion".into(), "26C5056a".into());
    plist::Value::Dictionary(version)
        .to_file_xml(sys.join("SystemVersion.plist"))
        .unwrap();
    let mut manifest = Vec::new();
    let assets = PathBuf::from(env::var_os("TEST_ASSETS").unwrap());
    assert!(bootlog::install(&tree, &assets, &mut manifest).is_err());
    assert!(manifest.is_empty());

    // Supply valid Intel headers for the utility checks without shipping macOS files.
    for rel in bootlog::TOOLS {
        let path = tree.join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::copy(assets.join("anathema-bootlog"), path).unwrap();
    }
    bootlog::install(&tree, &assets, &mut manifest).unwrap();
    let entries =
        anathema_media::apfs_tree::parse_manifest(std::str::from_utf8(&manifest).unwrap()).unwrap();
    for (rel, mode) in [
        ("usr/local/bin/anathema-bootlog", 0o755),
        ("Library/LaunchDaemons/com.anathema.bootlog.plist", 0o644),
    ] {
        let path = tree.join(rel);
        assert_eq!(entries[rel].mode, Some(mode));
        assert_eq!(
            fs::read(&path).unwrap(),
            fs::read(assets.join(path.file_name().unwrap())).unwrap()
        );
    }
    fs::remove_dir_all(tree).unwrap();
}
