#[cfg(any(target_os = "macos", test))]
mod collect;
#[cfg(any(target_os = "macos", test))]
mod device;
mod gpt;

use std::fs::File;
use std::io::{self, Write};

fn recover_early(dir: &std::path::Path) -> io::Result<Vec<u8>> {
    let mut newest = None;
    for slot in 0..3 {
        let path = dir.join(format!("early{slot}.log"));
        let bytes = match std::fs::read(path) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e),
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
    match (
        args.next().as_deref().and_then(|s| s.to_str()),
        args.next(),
        args.next(),
    ) {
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
                anathema_bootlog::latest(&mut file)?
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
