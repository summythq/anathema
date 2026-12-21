//! The library surface: typed options, events through the sink instead of stdout.

use std::sync::{Arc, Mutex};

#[test]
fn events_reach_the_sink_and_errors_come_back_as_fail() {
    let seen = Arc::new(Mutex::new(Vec::<serde_json::Value>::new()));
    let s = seen.clone();
    anathema_core::set_event_sink(move |v| s.lock().unwrap().push(v.clone()));
    // a missing source stops the build before any work, with a code the front end can act on
    let dir = std::env::temp_dir().join(format!("anathema-lib-api-{}", std::process::id()));
    let mut o = anathema_core::BuildOptions::new(&dir, dir.join("out"), "test-password-1");
    o.source = Some(dir.join("nothing.pkg").display().to_string());
    let err = anathema_core::build(&o).unwrap_err();
    anathema_core::clear_event_sink();
    if cfg!(unix) {
        let f = err.downcast_ref::<anathema_core::Fail>().expect("a Fail");
        assert_eq!(f.code, "fetch");
    }
    // `write_stick` refuses a confirm that does not match, and never emits `done` or `error` itself
    let o = anathema_core::WriteStickOptions { disk: "image:/nonexistent/a".into(), confirm: "image:/nonexistent/b".into(), out: dir.clone() };
    assert!(anathema_core::write_stick(&o).is_err());
    // nor a drive, whatever its name is
    let o = anathema_core::WriteStickOptions { disk: "no-such-drive".into(), confirm: "no-such-drive".into(), out: dir };
    assert_eq!(anathema_core::write_stick(&o).unwrap_err().downcast_ref::<anathema_core::Fail>().expect("a Fail").code, "use-flasher");
    assert!(seen.lock().unwrap().iter().all(|v| v["event"] != "done" && v["event"] != "error"));
}
