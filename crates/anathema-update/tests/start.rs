//! Which system starts: what the app asks the helper for, and what the helper publishes.
#![cfg(unix)]
mod common;

use anathema_startcfg::{self as startcfg, Choice, LEN, LOADER_KNOWS, MENU_KNOWS};
use anathema_update::updater::Updater;
use common::*;
use serde_json::{json, Value};
use std::io::Write;

const SETTINGS: &str = "anathema/start.cfg";
const INSTALLED: &str = "default=other\nname=Windows on a drive\npart=01010101010101010101010101010101\npath=\\EFI\\Microsoft\\Boot\\bootmgfw.efi\n";

fn image(settings: &str, menu: &str, loader: &str, next: &str) -> Mem {
    let mut own = fake_loader(1, 3000);
    own.extend(loader.as_bytes());
    let menu = format!("MZ anathema-start-menu 1 {menu}");
    let mut files = standard_files();
    files.extend([(SETTINGS, settings.as_bytes().to_vec()), ("EFI/Anathema/menu.efi", menu.into_bytes()), ("EFI/Anathema/BOOTX64.EFI", own), ("anathema/next.txt", next.into())]);
    let files: Vec<(&str, &[u8])> = files.iter().map(|(p, d)| (*p, d.as_slice())).collect();
    make_image(36, &files)
}

fn works(settings: &str) -> Mem {
    image(settings, MENU_KNOWS, LOADER_KNOWS, "ok\n")
}

fn helper<T>(env: &Env, disk: &Opener, session: &str, f: impl FnOnce(&Updater) -> T) -> T {
    let mut u = Updater::new(env.root(), key().verifying_key(), disk);
    (u.session, u.owner_ok) = (session.into(), &|_| true);
    f(&u)
}

/// A request as the app writes it, then a run of the helper. What it publishes afterwards.
fn ask(env: &Env, disk: &Opener, request: Option<Value>) -> Value {
    let requests = env.root().join("Library/Anathema/Updates/requests");
    std::fs::create_dir_all(&requests).unwrap();
    if let Some(r) = request {
        std::fs::write(requests.join("1-a.json"), r.to_string()).unwrap();
    }
    helper(env, disk, "s1", |u| u.process_queue());
    std::fs::read(env.root().join("Library/Anathema/Updates/start.json")).map(|b| serde_json::from_slice(&b).unwrap()).unwrap_or(Value::Null)
}

fn settings(disk: &Mem) -> String {
    String::from_utf8(snapshot(disk)[SETTINGS].clone()).unwrap()
}

fn choose(c: &str) -> Value {
    json!({"action":"start-choose","choice":c})
}

#[test]
fn the_choice_is_published_and_the_file_is_made_one_sector() {
    let (env, disk) = (Env::new(), Opener::new(works(INSTALLED)));
    let said = ask(&env, &disk, None);
    assert_eq!((&said["available"], &said["other"], &said["starts"], &said["once"]), (&json!(true), &json!("Windows on a drive"), &Value::Null, &json!(false)));
    let t = settings(&disk.mem);
    assert!(t.len() == LEN && t.starts_with(INSTALLED), "{t:?}");
    assert!(!snapshot(&disk.mem).contains_key("anathema/start.new"));
    // the loader's "ok" is all that is needed, and nothing else was written over
    assert_eq!(snapshot(&disk.mem)["anathema/xargs.txt"], standard_files()[3].1);
}

#[test]
fn nothing_is_offered_or_written_where_a_part_is_missing() {
    let unknown = format!("{INSTALLED}newer=1\n");
    let off = format!("{INSTALLED}next=off\n");
    for (what, disk, text) in [
        ("an older menu", image(INSTALLED, "", LOADER_KNOWS, "ok\n"), INSTALLED),
        ("an older loader", image(INSTALLED, MENU_KNOWS, "", "ok\n"), INSTALLED),
        ("the loader could not", image(INSTALLED, MENU_KNOWS, LOADER_KNOWS, "no: the PC did not take it\n"), INSTALLED),
        ("a settings file from the future", works(&unknown), &unknown),
        ("switched off", works(&off), &off),
        ("no readable other system", works("unread=a\ndefault=ask\n"), "unread=a\ndefault=ask\n"),
    ] {
        let (env, disk) = (Env::new(), Opener::new(disk));
        let said = ask(&env, &disk, Some(choose("macos")));
        assert_eq!((&said["available"], &said["answer"]["ok"]), (&json!(false), &json!(false)), "{what}");
        assert_eq!(said["answer"]["message"], "This PC can't change which system starts from macOS.", "{what}");
        assert_eq!(settings(&disk.mem), text, "{what}");
    }
    let (env, disk) = (Env::new(), Opener::new(standard_image()));
    assert_eq!(ask(&env, &disk, None), Value::Null, "a PC without a second system gets no file");
}

#[test]
fn requests_are_written_for_the_menu() {
    let (env, disk) = (Env::new(), Opener::new(works(INSTALLED)));
    let cfg = |disk: &Opener| startcfg::read(&settings(&disk.mem)).unwrap();
    for c in ["macos", "other", "ask"] {
        let said = ask(&env, &disk, Some(choose(c)));
        assert_eq!((&said["answer"]["ok"], &said["want"]), (&json!(true), &json!(c)));
        assert_eq!(cfg(&disk).want, Choice::of(c));
    }
    let said = ask(&env, &disk, Some(json!({"action":"start-once"})));
    assert_eq!((&said["once"], &said["want"]), (&json!(true), &json!("ask")));
    // what the PC does already is nothing to ask for, and takes back what was asked
    let known = startcfg::changed(&settings(&disk.mem), &[("starts", Some("other"))]).unwrap();
    let (env, disk) = (Env::new(), Opener::new(works(&known)));
    let said = ask(&env, &disk, Some(choose("other")));
    assert_eq!((&said["want"], &said["once"], &said["starts"]), (&Value::Null, &json!(false), &json!("other")));
    assert_eq!(ask(&env, &disk, Some(choose("both")))["answer"]["message"], "That request was not understood.");
    assert_eq!(cfg(&disk).want, None);
}

#[test]
fn a_power_cut_leaves_a_file_the_menu_understands() {
    for writes in 0.. {
        let (env, mut disk) = (Env::new(), Opener::new(works(INSTALLED)));
        disk.fail_from = Some(writes);
        let said = ask(&env, &disk, Some(choose("macos")));
        let t = settings(&disk.mem);
        let c = startcfg::read(&t).unwrap_or_else(|| panic!("after {writes} writes: {t:?}"));
        assert!(!c.macos_first && c.once.is_none() && matches!(c.want, None | Some(Choice::MacOs)), "after {writes} writes: {t:?}");
        if said["answer"]["ok"] == true {
            assert_eq!(c.want, Some(Choice::MacOs));
            // the run got through without reaching the cut
            if writes > 40 {
                break;
            }
        }
        assert!(writes < 200);
    }
}

/// An undo restarts this PC: macOS has to come up also where the menu asks or goes to the other system.
#[test]
fn an_update_or_undo_keeps_macos_first_and_refuses_the_app() {
    let before = startcfg::changed(INSTALLED, &[("ask", Some("1")), ("once", Some("other")), ("want", Some("other"))]).unwrap();
    let mut files = standard_files();
    files.push(("anathema/xargs.txt.prev", b"-v old".to_vec()));
    let mem = works(&before);
    {
        let fs = fatfs::FileSystem::new(mem.clone(), fatfs::FsOptions::new()).unwrap();
        fs.root_dir().create_file("anathema/xargs.txt.prev").unwrap().write_all(b"-v old").unwrap();
    }
    let (env, disk) = (Env::new(), Opener::new(mem));
    let mut install = env.install();
    install["previous"] = json!({"system":"0.0.9","components":{}});
    env.write_install(&install);
    std::fs::create_dir_all(env.root().join("Library/Anathema/Updates")).unwrap();
    std::fs::write(env.root().join("Library/Anathema/Updates/applied.json"), json!({"version":"0.1.0","targets":["anathema/xargs.txt"]}).to_string()).unwrap();
    helper(&env, &disk, "s1", |u| u.rollback());
    assert_eq!(env.status()["state"], "rolled-back", "{}", env.status());
    let during = startcfg::read(&settings(&disk.mem)).unwrap();
    assert_eq!((during.macos_first, during.ask, during.once, during.want), (true, false, None, None));
    // the note as a helper from before reads it, which an undo can bring back: the session and the file's hash
    let note = std::fs::read_to_string(env.root().join("Library/Anathema/Updates/other-first")).unwrap();
    assert_eq!(note, format!("s1\n{}\n", sha_hex(settings(&disk.mem).as_bytes())));

    let said = ask(&env, &disk, Some(choose("other")));
    assert_eq!(said["answer"]["message"], "An update is being installed. Try again when it has finished.");
    assert_eq!(startcfg::read(&settings(&disk.mem)).unwrap().want, None);

    // the menu writes down what it sees on the way
    let noted = startcfg::changed(&settings(&disk.mem), &[("starts", Some("macos"))]).unwrap();
    {
        let fs = fatfs::FileSystem::new(disk.mem.clone(), fatfs::FsOptions::new()).unwrap();
        fs.root_dir().open_file(SETTINGS).unwrap().write_all(noted.as_bytes()).unwrap();
    }
    helper(&env, &disk, "s2", |u| u.process_queue());
    let after = startcfg::read(&settings(&disk.mem)).unwrap();
    assert_eq!((after.macos_first, after.ask), (false, true), "{}", settings(&disk.mem));
    assert!(!env.root().join("Library/Anathema/Updates/other-first").exists());
}
