//! Compiled into the optional beta1 WSL image builder only.
use anyhow::{ensure, Context, Result};
use std::fs;
use std::io::{Read, Write};
use std::path::Path;

pub const TOOLS: &[&str] = &[
    "usr/sbin/diskutil",
    "usr/bin/plutil",
    "sbin/dmesg",
    "usr/bin/uptime",
    "bin/ps",
    "bin/launchctl",
    "usr/bin/log",
];

pub fn verify(path: &Path) -> Result<()> {
    let mut header = [0u8; 32];
    fs::File::open(path)
        .with_context(|| format!("missing {}", path.display()))?
        .read_exact(&mut header)?;
    ensure!(
        header[..8] == [0xcf, 0xfa, 0xed, 0xfe, 7, 0, 0, 1] && header[12..16] == 2u32.to_le_bytes(),
        "expected Intel executable: {}",
        path.display()
    );
    Ok(())
}

pub fn install(tree: &Path, assets: &Path, manifest: &mut Vec<u8>) -> Result<()> {
    let version =
        plist::Value::from_file(tree.join("System/Library/CoreServices/SystemVersion.plist"))?;
    ensure!(
        version
            .as_dictionary()
            .and_then(|d| d.get("ProductBuildVersion"))
            .and_then(plist::Value::as_string)
            == Some("26C5056a"),
        "expected macOS 27.3 build 26C5056a"
    );
    for rel in TOOLS {
        verify(&tree.join(rel))?;
    }
    verify(&assets.join("anathema-bootlog"))?;
    for (name, folder, mode) in [
        ("anathema-bootlog", "usr/local/bin", 0o755),
        ("com.anathema.bootlog.plist", "Library/LaunchDaemons", 0o644),
    ] {
        let rel = format!("{folder}/{name}");
        let parent = tree.join(folder);
        fs::create_dir_all(&parent)?;
        ensure!(
            parent.canonicalize()?.starts_with(tree.canonicalize()?),
            "invalid install directory"
        );
        let mut file = fs::File::create_new(tree.join(&rel))?;
        file.write_all(&fs::read(assets.join(name))?)?;
        writeln!(
            manifest,
            "\n{}",
            serde_json::json!({"p":rel, "t":"f", "u":0, "g":0, "m":mode})
        )?;
    }
    Ok(())
}
