//! For tools/release/system-update.sh --programs: pack-programs NEW-TREE OLD-TREE OUT.tar

fn main() {
    let args: Vec<std::path::PathBuf> = std::env::args_os().skip(1).map(Into::into).collect();
    let [new, old, out] = &args[..] else {
        eprintln!("usage: pack-programs NEW-TREE OLD-TREE OUT.tar");
        std::process::exit(2);
    };
    match anathema_update::programs::pack(new, old, out) {
        Ok(paths) => paths.iter().for_each(|p| println!("replaces {p}")),
        Err(e) => {
            eprintln!("pack-programs: {e}");
            std::process::exit(1);
        }
    }
}
