//! The text installer's way into this crate (textcli.rs says what it does).

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match anathema_installer::textcli::run(&args) {
        Ok(mut v) => {
            v["ok"] = true.into();
            println!("{v}");
        }
        Err(e) => {
            println!("{}", serde_json::json!({"ok": false, "error": e}));
            std::process::exit(1);
        }
    }
}
