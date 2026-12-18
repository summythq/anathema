//! anathema-scan: prints every Mach-O of each app with its class and translation order.
//! Read-only. usage: anathema-scan APP...

use anathema_translate::macho::{self, Kind};
use anathema_translate::scan::{scan, walk};
use std::path::Path;

fn main() {
    for app in std::env::args().skip(1) {
        let Ok(app) = Path::new(&app).canonicalize() else {
            eprintln!("{app}: not found");
            continue;
        };
        let items = scan(&app).unwrap_or_else(|e| {
            eprintln!("{}: {e}", app.display());
            vec![]
        });
        let mut files = vec![];
        if let Err(e) = walk(&app, &mut files) {
            eprintln!("{}: {e}", app.display());
        }
        for f in files {
            let Ok(m) = macho::read(&f) else { continue };
            let class = match m.kind {
                Kind::Arm64Only => items.iter().find(|i| i.path == f).map(|i| format!("arm64 {:?}", i.phase)).unwrap_or("arm64 -".into()),
                Kind::HasX86 => "x86".into(),
                Kind::Other => continue,
            };
            println!("{}\t{class}\t{}", app.display(), f.display());
        }
    }
}
