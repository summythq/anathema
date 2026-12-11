fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Err(e) = anathema_rootapply::run(&args) {
        eprintln!("anathema-rootapply: {e:#}");
        std::process::exit(1);
    }
}
