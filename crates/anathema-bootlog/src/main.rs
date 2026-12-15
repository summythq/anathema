#[cfg(any(target_os = "macos", test))]
mod collect;
#[cfg(any(target_os = "macos", test))]
mod device;
mod esp;
mod gpt;

use std::fs::File;
use std::io::{self, Read, Write};

fn read_early(path: &std::path::Path) -> io::Result<Vec<u8>> {
    const LIMIT: u64 = 4 << 20;
    let meta = std::fs::symlink_metadata(path)?;
    if !meta.is_file() || meta.len() > LIMIT {
        return Err(io::Error::other("expected a regular file of at most 4 MiB"));
    }
    let mut data = Vec::new();
    File::open(path)?.take(LIMIT + 1).read_to_end(&mut data)?;
    if data.len() as u64 > LIMIT {
        return Err(io::Error::other("early log exceeds 4 MiB"));
    }
    Ok(data)
}

fn recover_early(dir: &std::path::Path) -> io::Result<Vec<u8>> {
    let mut newest = None;
    for slot in 0..3 {
        let path = dir.join(format!("early{slot}.log"));
        let bytes = match read_early(&path) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => {
                eprintln!("Skipping early{slot}.log: {e}");
                continue;
            }
        };
        if let Some(n) = anathema_xboot::early::sequence(&bytes) {
            if newest.as_ref().is_none_or(|(prev, _)| n > *prev) {
                newest = Some((n, bytes));
            }
        }
    }
    newest.map(|(_, body)| body).ok_or_else(|| io::Error::other("no complete early log"))
}

fn main() -> io::Result<()> {
    let mut args = std::env::args_os().skip(1);
    let command = args.next();
    let mode = command.as_deref().and_then(|s| s.to_str());
    if matches!(mode, None | Some("--help")) {
        eprintln!("Export reports to a new folder: anathema-bootlog export-disk GPT_DISK NEW_DIR");
    }
    match (mode, args.next(), args.next()) {
        (Some("export-disk"), Some(path), Some(dir)) if args.next().is_none() => {
            export_disk(File::open(path)?, std::path::Path::new(&dir))
        }
        (Some("export-disk"), _, _) => Err(io::Error::other(
            "usage: anathema-bootlog export-disk GPT_DISK NEW_DIR",
        )),
        #[cfg(target_os = "macos")]
        (Some("record"), None, None) => {
            let mut file = device::open()?;
            anathema_bootlog::latest(&mut file)?;
            collect::run(&mut file)
        }
        (Some("recover-early"), Some(dir), None) => {
            io::stdout().lock().write_all(&recover_early(std::path::Path::new(&dir))?)
        }
        (Some(mode @ ("recover" | "recover-disk")), Some(path), None) => {
            let mut file = File::open(path)?;
            let snapshot = if mode == "recover-disk" {
                gpt::recover(&mut file)?
            } else {
                let meta = file.metadata()?;
                if meta.is_file() && meta.len() != anathema_bootlog::PARTITION_SIZE {
                    return Err(io::Error::other("expected a 64 MiB partition image"));
                }
                gpt::snapshot(&mut file, 0)?
            }
            .ok_or_else(|| io::Error::other("no complete bootlog snapshot"))?;
            eprintln!(
                "Recovered save {} ({} bytes)",
                snapshot.sequence,
                snapshot.data.len()
            );
            io::stdout().lock().write_all(&snapshot.data)
        }
        _ => Err(io::Error::other(
            "usage: anathema-bootlog recover PARTITION | recover-disk GPT_DISK | recover-early DIR",
        )),
    }
}

fn export_disk(mut disk: File, out: &std::path::Path) -> io::Result<()> {
    let layout = gpt::layout(&mut disk)?;
    let mut reports = Vec::new();
    if let Some(region) = layout.esp {
        match esp::reports(&mut disk, region) {
            Ok(files) => reports = files,
            Err(e) => eprintln!("Skipping EFI reports: {e}"),
        }
    }
    if let Some(region) = layout.log {
        match gpt::snapshot(&mut disk, region.offset) {
            Ok(Some(s)) => {
                eprintln!("Found userspace save {}", s.sequence);
                reports.push(("bootlog.txt", s.data));
            }
            Ok(None) => eprintln!("No complete userspace snapshot"),
            Err(e) => eprintln!("Skipping userspace snapshot: {e}"),
        }
    }
    if reports.is_empty() {
        return Err(io::Error::other("no boot reports found"));
    }
    // Never merge runs or overwrite a previous export. Restrict private logs
    // to the current user where Unix directory permissions are available.
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut std::fs::DirBuilder::new(), 0o700).create(out)?;
    #[cfg(not(unix))]
    std::fs::create_dir(out)?;
    for (name, data) in reports {
        let mut file = File::create_new(out.join(name))?;
        file.write_all(&data)?;
        file.sync_all()?;
        eprintln!("Exported {name} ({} bytes)", data.len());
    }
    eprintln!("Reports can span different boots. Review private logs before sharing.");
    Ok(())
}
