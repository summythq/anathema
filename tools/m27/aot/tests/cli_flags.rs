use std::process::Command;

fn m27aot(args: &[&str]) -> (i32, String) {
    let o = Command::new(env!("CARGO_BIN_EXE_m27aot")).args(args).output().unwrap();
    (o.status.code().unwrap_or(-1), String::from_utf8_lossy(&o.stderr).into_owned())
}

#[test]
fn unknown_option_is_an_error_not_the_input() {
    let (code, err) = m27aot(&["/nonexistent/in", "-o", "/nonexistent/out", "--bogus-flag"]);
    assert_ne!(code, 0);
    assert!(err.contains("unknown option --bogus-flag"), "{err}");
}

#[test]
fn name_takes_its_value_and_leaves_the_input_alone() {
    // anathema-core passes --name PROGRAM after the input: the input must stay the input
    let dir = std::env::temp_dir().join(format!("m27aot-cli-{}", std::process::id()));
    let (code, err) = m27aot(&["/nonexistent/in", "-o", "/nonexistent/out", "--work", dir.to_str().unwrap(), "--name", "Finder"]);
    let _ = std::fs::remove_dir_all(&dir);
    assert_ne!(code, 0);
    assert!(err.contains("/nonexistent/in"), "{err}");
    assert!(!err.contains("Finder:"), "{err}");
}

#[test]
fn two_inputs_are_an_error() {
    let (code, err) = m27aot(&["/nonexistent/a", "/nonexistent/b", "-o", "/nonexistent/out"]);
    assert_ne!(code, 0);
    assert!(err.contains("two inputs"), "{err}");
}

#[test]
fn x86_fma_is_an_option_and_the_report_says_so() {
    let dir = std::env::temp_dir().join(format!("m27aot-fma-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let rep = dir.join("r.json");
    let (code, err) = m27aot(&["/nonexistent/in", "-o", "/nonexistent/out", "--x86-fma", "--report", rep.to_str().unwrap()]);
    let txt = std::fs::read_to_string(&rep).unwrap_or_default();
    let _ = std::fs::remove_dir_all(&dir);
    assert_ne!(code, 0);
    assert!(!err.contains("unknown option"), "{err}");
    assert!(txt.contains("\"x86_fma\": true"), "{txt}");
}
