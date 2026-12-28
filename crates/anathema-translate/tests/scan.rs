//! Synthetic headers only: no Apple or third-party binaries in git.

use anathema_translate::daemon::Daemon;
use anathema_translate::macho::{parse, Kind};
use anathema_translate::manifest::{Entry, Manifest, State};
use anathema_translate::scan::{scan, Phase};
use std::io::Cursor;
use std::path::{Path, PathBuf};

const X86: u32 = 0x0100_0007;
const ARM: u32 = 0x0100_000c;

/// A thin 64-bit header with LC_LOAD_DYLIB (0xc) and LC_RPATH commands.
fn thin(cpu: u32, dylibs: &[&str], rpaths: &[&str]) -> Vec<u8> {
    let mut cmds = vec![];
    for (cmd, at, s) in dylibs.iter().map(|s| (0xcu32, 24u32, s)).chain(rpaths.iter().map(|s| (0x8000_001c, 12, s))) {
        let len = (at as usize + s.len() + 8) & !7;
        let mut c = vec![0u8; len];
        c[..4].copy_from_slice(&cmd.to_le_bytes());
        c[4..8].copy_from_slice(&(len as u32).to_le_bytes());
        c[8..12].copy_from_slice(&at.to_le_bytes());
        c[at as usize..at as usize + s.len()].copy_from_slice(s.as_bytes());
        cmds.extend(c);
    }
    let n = (dylibs.len() + rpaths.len()) as u32;
    let mut v: Vec<u8> = [0xfeed_facfu32, cpu, 0, 2, n, cmds.len() as u32, 0, 0].iter().flat_map(|x| x.to_le_bytes()).collect();
    v.extend(cmds);
    v
}

fn fat(slices: &[(u32, Vec<u8>)], wide: bool) -> Vec<u8> {
    let entry = if wide { 32 } else { 20 };
    let mut off = 8 + entry * slices.len();
    let mut v: Vec<u8> = [if wide { 0xcafe_babfu32 } else { 0xcafe_babe }, slices.len() as u32].iter().flat_map(|x| x.to_be_bytes()).collect();
    for (cpu, s) in slices {
        v.extend(cpu.to_be_bytes());
        v.extend(0u32.to_be_bytes());
        if wide {
            v.extend((off as u64).to_be_bytes());
            v.extend((s.len() as u64).to_be_bytes());
            v.extend([0u8; 8]);
        } else {
            v.extend((off as u32).to_be_bytes());
            v.extend((s.len() as u32).to_be_bytes());
            v.extend([0u8; 4]);
        }
        off += s.len();
    }
    slices.iter().for_each(|(_, s)| v.extend(s));
    v
}

fn kind(b: &[u8]) -> Kind {
    parse(&mut Cursor::new(b)).unwrap().kind
}

#[test]
fn classifies_thin_and_fat() {
    let (a, x) = (thin(ARM, &[], &[]), thin(X86, &[], &[]));
    assert_eq!(kind(&a), Kind::Arm64Only);
    assert_eq!(kind(&x), Kind::HasX86);
    for wide in [false, true] {
        assert_eq!(kind(&fat(&[(ARM, a.clone())], wide)), Kind::Arm64Only);
        assert_eq!(kind(&fat(&[(ARM, a.clone()), (X86, x.clone())], wide)), Kind::HasX86);
    }
    // a Java class file: same magic, version 52 where the slice count would be
    assert_eq!(kind(&[0xca, 0xfe, 0xba, 0xbe, 0, 0, 0, 52, 1, 2, 3]), Kind::Other);
    assert_eq!(kind(b"#!/bin/sh\n"), Kind::Other);
    assert_eq!(kind(b""), Kind::Other);
    // a fat static library has no Mach-O in its slice
    assert_eq!(kind(&fat(&[(ARM, b"!<arch>\nstuff".to_vec())], false)), Kind::Other);
    // cut off in the middle of the load commands
    assert_eq!(kind(&thin(ARM, &["@rpath/a"], &[])[..40]), Kind::Arm64Only);
}

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("anathema-translate-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d.canonicalize().unwrap()
}

fn put(root: &Path, rel: &str, data: &[u8]) -> PathBuf {
    let p = root.join(rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(&p, data).unwrap();
    p
}

fn app(root: &Path) -> PathBuf {
    let app = root.join("Demo.app");
    put(&app, "Contents/Info.plist", b"<?xml version=\"1.0\"?><plist version=\"1.0\"><dict><key>CFBundleExecutable</key><string>demo</string></dict></plist>");
    put(&app, "Contents/MacOS/demo", &thin(ARM, &["@rpath/Kit.framework/Kit", "/usr/lib/libSystem.B.dylib"], &["@executable_path/../Frameworks"]));
    put(&app, "Contents/Frameworks/Kit.framework/Kit", &thin(ARM, &["@loader_path/libdep.dylib"], &[]));
    put(&app, "Contents/Frameworks/Kit.framework/libdep.dylib", &thin(ARM, &[], &[]));
    put(&app, "Contents/Frameworks/lazy.dylib", &thin(ARM, &[], &[]));
    put(&app, "Contents/Frameworks/universal.dylib", &fat(&[(ARM, thin(ARM, &[], &[])), (X86, thin(X86, &[], &[]))], false));
    put(&app, "Contents/PlugIns/p.bundle/Contents/MacOS/p", &thin(ARM, &[], &[]));
    put(&app, "Contents/XPCServices/s.xpc/Contents/MacOS/s", &thin(ARM, &[], &[]));
    put(&app, "Contents/Resources/readme.txt", b"hello");
    app
}

#[test]
fn orders_a_bundle_by_when_it_is_needed() {
    let root = tmp("scan");
    let app = app(&root);
    let got: Vec<(String, Phase)> = scan(&app)
        .unwrap()
        .into_iter()
        .map(|i| (i.path.file_name().unwrap().to_string_lossy().into_owned(), i.phase))
        .collect();
    let want = [
        ("demo", Phase::Launch),
        ("Kit", Phase::Launch),
        ("libdep.dylib", Phase::Launch),
        ("s", Phase::Helper),
        ("p", Phase::Plugin),
        ("lazy.dylib", Phase::Other),
    ];
    assert_eq!(got, want.map(|(n, p)| (n.to_string(), p)));
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn manifest_round_trip() {
    let root = tmp("manifest");
    let path = root.join("manifest.tsv");
    let mut m = Manifest::default();
    let e = Entry { app: "/A.app".into(), input: "i".into(), translator: "t".into(), state: State::Failed, output: PathBuf::new() };
    m.entries.insert("/A.app/Contents/MacOS/a b".into(), e);
    m.save(&path).unwrap();
    assert_eq!(Manifest::load(&path).unwrap().entries, m.entries);
    std::fs::remove_dir_all(root).unwrap();
}

#[cfg(unix)]
#[test]
fn daemon_translates_and_leaves_the_app_alone() {
    use std::os::unix::fs::PermissionsExt;
    let root = tmp("daemon");
    let app = app(&root);
    // a stand-in for m27aot: <input> -o <output>
    let fake = put(&root, "m27aot", b"#!/bin/sh\n[ \"$1\" = --dump-ident ] && exit 0\necho \"$@\" >> \"$0.args\"\ncp \"$1\" \"$3\"\n");
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
    let exe = app.join("Contents/MacOS/demo");
    let before = std::fs::read(&exe).unwrap();
    let d = Daemon::new(root.join("state"), fake.clone()).unwrap();
    assert_eq!(d.status(&exe), "unknown");
    d.process(&app).unwrap();
    assert!(d.status(&exe).starts_with("ready "), "{}", d.status(&exe));
    assert_eq!(std::fs::read(&exe).unwrap(), before);
    assert!(std::fs::read_dir(root.join("state/staging")).unwrap().count() > 0);
    let args = std::fs::read_to_string(root.join("m27aot.args")).unwrap();
    assert!(args.contains("--backend cranelift") && args.contains("--ident demo") && args.contains("--name demo"), "{args}");
    // a translator that fails is reported, and a new translator gets a new try
    std::fs::write(&fake, b"#!/bin/sh\necho nope >&2\nexit 1\n").unwrap();
    d.process(&app).unwrap();
    assert_eq!(d.status(&exe), "failed");
    std::fs::remove_dir_all(root).unwrap();
}

/// Layout and architectures as seen in shipping apps (Sparkle-style versioned frameworks,
/// XPC services inside them, login items, app extensions, universal and Intel-only parts, an
/// iOS app in a Wrapper), rebuilt from headers alone.
#[cfg(unix)]
#[test]
fn real_world_layout() {
    use std::os::unix::fs::symlink;
    let root = tmp("layout");
    let app = root.join("Mixed.app");
    let arm = thin(ARM, &[], &[]);
    let x = thin(X86, &[], &[]);
    let both = fat(&[(X86, x.clone()), (ARM, arm.clone())], false);
    put(&app, "Contents/MacOS/Mixed", &thin(ARM, &["@rpath/Up.framework/Versions/B/Up"], &["@loader_path/../Frameworks"]));
    let fw = "Contents/Frameworks/Up.framework/Versions/B";
    put(&app, &format!("{fw}/Up"), &arm);
    put(&app, &format!("{fw}/XPCServices/i.xpc/Contents/MacOS/i"), &arm);
    put(&app, &format!("{fw}/XPCServices/u.xpc/Contents/MacOS/u"), &both);
    put(&app, "Contents/Library/LoginItems/L.app/Contents/MacOS/L", &arm);
    put(&app, "Contents/PlugIns/w.appex/Contents/MacOS/w", &arm);
    put(&app, "Contents/Resources/intel-helper", &x);
    put(&app, "Contents/Resources/static.a", &fat(&[(ARM, b"!<arch>\n".to_vec())], false));
    symlink("B", app.join("Contents/Frameworks/Up.framework/Versions/Current")).unwrap();
    symlink("Versions/Current/Up", app.join("Contents/Frameworks/Up.framework/Up")).unwrap();
    put(&app, "Wrapper/iOS.app/iOS", &arm);
    let got: Vec<(String, Phase)> = scan(&app)
        .unwrap()
        .into_iter()
        .map(|i| (i.path.file_name().unwrap().to_string_lossy().into_owned(), i.phase))
        .collect();
    let want = [("Mixed", Phase::Launch), ("Up", Phase::Launch), ("i", Phase::Helper), ("L", Phase::Helper), ("w", Phase::Plugin)];
    assert_eq!(got, want.map(|(n, p)| (n.to_string(), p)));
    std::fs::remove_dir_all(root).unwrap();
}

#[cfg(unix)]
#[test]
fn installs_in_place_and_undoes() {
    use std::os::unix::fs::PermissionsExt;
    let root = tmp("install");
    let app = app(&root);
    // "translates" by writing an Intel header, as the real output would have
    let x = put(&root, "x86", &thin(X86, &[], &[]));
    let fake = put(&root, "m27aot", format!("#!/bin/sh\n[ \"$1\" = --dump-ident ] && exit 0\ncp '{}' \"$3\"\n", x.display()).as_bytes());
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
    let exe = app.join("Contents/MacOS/demo");
    std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o4755)).unwrap();
    let before = std::fs::read(&exe).unwrap();
    let d = Daemon::new(root.join("state"), fake).unwrap().installing(true);
    d.process(&app).unwrap();
    assert_eq!(kind(&std::fs::read(&exe).unwrap()), Kind::HasX86);
    assert_eq!(std::fs::metadata(&exe).unwrap().permissions().mode() & 0o7777, 0o755);
    assert!(scan(&app).unwrap().is_empty());
    assert_eq!(std::fs::read(app.join("Contents/Resources/readme.txt")).unwrap(), b"hello");
    d.process(&app).unwrap();
    d.undo(&app).unwrap();
    assert_eq!(std::fs::read(&exe).unwrap(), before);
    assert_eq!(std::fs::metadata(&exe).unwrap().permissions().mode() & 0o7777, 0o4755);
    // an undone version stays undone, a new version is translated again
    d.process(&app).unwrap();
    assert_eq!(std::fs::read(&exe).unwrap(), before);
    put(&app, "Contents/MacOS/demo", &thin(ARM, &["/usr/lib/libSystem.B.dylib"], &[]));
    d.process(&app).unwrap();
    assert_eq!(kind(&std::fs::read(&exe).unwrap()), Kind::HasX86);
    // and a translated app that was changed since is not overwritten by undo
    std::fs::write(&exe, b"changed").unwrap();
    assert!(d.undo(&app).is_err());
    std::fs::remove_dir_all(root).unwrap();
}

/// Apple's own codesign judges the seal: an app with a framework and a helper tool whose code
/// was replaced by freshly signed files, as installing a translation does.
#[cfg(target_os = "macos")]
#[test]
fn reseals_so_that_codesign_accepts_it() {
    use std::process::Command;
    let run = |cmd: &str, args: &[&str]| Command::new(cmd).args(args).output().unwrap();
    let root = tmp("seal");
    let app = root.join("Demo.app");
    let plist = |exe: &str, id: &str| {
        format!("<?xml version=\"1.0\"?><plist version=\"1.0\"><dict><key>CFBundleExecutable</key><string>{exe}</string><key>CFBundleIdentifier</key><string>{id}</string></dict></plist>")
    };
    put(&app, "Contents/Info.plist", plist("demo", "test.demo").as_bytes());
    let fw = app.join("Contents/Frameworks/Kit.framework");
    put(&fw, "Versions/A/Resources/Info.plist", plist("Kit", "test.kit").as_bytes());
    std::os::unix::fs::symlink("A", fw.join("Versions/Current")).unwrap();
    std::os::unix::fs::symlink("Versions/Current/Kit", fw.join("Kit")).unwrap();
    put(&app, "Contents/Resources/a <b> & c.txt", b"data");
    let src = put(&root, "m.c", b"int main(void){return 0;}\n");
    std::fs::create_dir_all(app.join("Contents/MacOS")).unwrap();
    let binaries = ["Contents/MacOS/demo", "Contents/MacOS/tool", "Contents/Frameworks/Kit.framework/Versions/A/Kit"];
    let changed: Vec<PathBuf> = binaries.iter().map(|b| app.join(b)).collect();
    for b in &changed {
        let out = b.to_str().unwrap();
        assert!(run("cc", &["-arch", "x86_64", "-o", out, src.to_str().unwrap()]).status.success());
        // signed on its own, the way m27aot leaves it
        let alone = root.join("alone");
        std::fs::copy(b, &alone).unwrap();
        assert!(run("codesign", &["-f", "-s", "-", "-i", "test.alone", alone.to_str().unwrap()]).status.success());
        std::fs::copy(&alone, b).unwrap();
    }
    let verify = || run("codesign", &["--verify", "--deep", "--strict", app.to_str().unwrap()]);
    assert!(!verify().status.success());
    anathema_translate::seal::reseal(&app, &changed).unwrap();
    let out = verify();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    std::fs::write(app.join("Contents/Resources/a <b> & c.txt"), b"tampered").unwrap();
    assert!(!verify().status.success());

    // hostile links where the seal is written: nothing outside the app may change
    let outside = root.join("outside");
    let target = put(&outside, "CodeResources", b"keep me");
    let resources = app.join("Contents/_CodeSignature/CodeResources");
    std::fs::remove_file(&resources).unwrap();
    std::os::unix::fs::symlink(&target, &resources).unwrap();
    anathema_translate::seal::reseal(&app, &changed).unwrap();
    assert_eq!(std::fs::read(&target).unwrap(), b"keep me");
    assert!(verify().status.success());
    std::fs::remove_dir_all(resources.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(&outside, resources.parent().unwrap()).unwrap();
    assert!(anathema_translate::seal::reseal(&app, &changed).is_err());
    assert_eq!(std::fs::read(&target).unwrap(), b"keep me");
    std::fs::remove_file(resources.parent().unwrap()).unwrap();
    std::fs::rename(app.join("Contents/MacOS"), outside.join("MacOS")).unwrap();
    std::os::unix::fs::symlink(outside.join("MacOS"), app.join("Contents/MacOS")).unwrap();
    let program = std::fs::read(outside.join("MacOS/demo")).unwrap();
    assert!(anathema_translate::seal::reseal(&app, &changed).is_err());
    assert_eq!(std::fs::read(outside.join("MacOS/demo")).unwrap(), program);
    std::fs::remove_dir_all(root).unwrap();
}

/// An app is someone else's data and the daemon is root: links in it must not steer any write.
#[cfg(unix)]
#[test]
fn links_in_an_app_change_nothing_outside_it() {
    use anathema_translate::install;
    use std::os::unix::fs::{symlink, PermissionsExt};
    let root = tmp("links");
    let outside = root.join("outside");
    let secret = put(&outside, "demo", &thin(ARM, &[], &[]));
    let before = std::fs::read(&secret).unwrap();
    let untouched = || {
        assert_eq!(std::fs::read(&secret).unwrap(), before);
        assert_eq!(std::fs::read_dir(&outside).unwrap().count(), 1);
    };
    // the writers themselves: a linked file is replaced, a linked folder is refused
    let dir = root.join("write");
    std::fs::create_dir_all(&dir).unwrap();
    symlink(&secret, dir.join("file")).unwrap();
    symlink(&outside, dir.join("folder")).unwrap();
    let me = std::os::unix::fs::MetadataExt::uid(&std::fs::metadata(&dir).unwrap());
    let group = std::os::unix::fs::MetadataExt::gid(&std::fs::metadata(&dir).unwrap());
    assert!(install::open_read(&dir.join("file")).is_err());
    assert!(install::replace(&dir.join("file"), &secret).is_err());
    assert!(install::replace(&dir.join("folder/demo"), &secret).is_err());
    assert!(install::write_new(&dir.join("folder/demo"), b"x", me, group, 0o644).is_err());
    assert!(install::make_dir(&dir.join("folder"), me, group).is_err());
    install::write_new(&dir.join("file"), b"x", me, group, 0o644).unwrap();
    assert!(!std::fs::symlink_metadata(dir.join("file")).unwrap().is_symlink());
    untouched();
    // the daemon, on apps whose folders lead outside
    let fake = put(&root, "m27aot", b"#!/bin/sh\n[ \"$1\" = --dump-ident ] && exit 0\ncp \"$1\" \"$3\"\n");
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
    let d = Daemon::new(root.join("state"), fake).unwrap().installing(true);
    for (name, link) in [("MacOS.app", "Contents/MacOS"), ("Contents.app", "Contents")] {
        let app = root.join(name);
        let at = app.join(link);
        std::fs::create_dir_all(at.parent().unwrap()).unwrap();
        symlink(&outside, &at).unwrap();
        d.process(&app).unwrap();
        untouched();
    }
    std::fs::remove_dir_all(root).unwrap();
}

#[cfg(unix)]
#[test]
fn a_linked_info_plist_is_not_read() {
    use anathema_translate::scan::main_executable;
    let root = tmp("plist");
    let app = app(&root);
    assert!(main_executable(&app).is_some());
    let plist = app.join("Contents/Info.plist");
    std::fs::rename(&plist, root.join("elsewhere.plist")).unwrap();
    std::os::unix::fs::symlink(root.join("elsewhere.plist"), &plist).unwrap();
    assert_eq!(main_executable(&app), None);
    std::fs::remove_dir_all(root).unwrap();
}

/// A stand-in translator that writes an Intel header and runs `also` while it "translates".
#[cfg(unix)]
fn translator(root: &Path, also: &str) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let x = put(root, "x86", &thin(X86, &[], &[]));
    let script = format!("#!/bin/sh\n[ \"$1\" = --dump-ident ] && exit 0\n{also}\ncp '{}' \"$3\"\n", x.display());
    let fake = put(root, "m27aot", script.as_bytes());
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
    fake
}

#[cfg(unix)]
#[test]
fn the_kept_original_is_closed_to_other_users() {
    use std::os::unix::fs::PermissionsExt;
    let root = tmp("kept");
    let app = app(&root);
    let d = Daemon::new(root.join("state"), translator(&root, "")).unwrap().installing(true);
    d.process(&app).unwrap();
    let slot = std::fs::read_dir(root.join("state/apps")).unwrap().next().unwrap().unwrap().path();
    assert!(slot.join("original/Demo.app").is_dir());
    assert_eq!(std::fs::metadata(slot.join("original")).unwrap().permissions().mode() & 0o777, 0o700);
    std::fs::remove_dir_all(root).unwrap();
}

#[cfg(unix)]
#[test]
fn an_app_that_changes_under_us_is_left_alone() {
    // an update arriving mid-translation: a rewritten file, or only a new link
    for (name, change) in [("file", "echo new > '{app}/Contents/Resources/readme.txt'"), ("link", "ln -sf x '{app}/Contents/Resources/new-link'")] {
        let root = tmp(&format!("changed-{name}"));
        let app = app(&root);
        let exe = app.join("Contents/MacOS/demo");
        let before = std::fs::read(&exe).unwrap();
        let change = change.replace("{app}", app.to_str().unwrap());
        let d = Daemon::new(root.join("state"), translator(&root, &change)).unwrap().installing(true);
        let err = d.process(&app).unwrap_err().to_string();
        assert!(err.contains("changed while"), "{err}");
        assert_eq!(std::fs::read(&exe).unwrap(), before);
        std::fs::remove_dir_all(root).unwrap();
    }
}

/// The place for the original can't be made: the app has to stay as it is, not lose its only original.
#[cfg(unix)]
#[test]
fn nothing_is_exchanged_without_a_place_for_the_original() {
    let root = tmp("no-place");
    let app = app(&root);
    let exe = app.join("Contents/MacOS/demo");
    let before = std::fs::read(&exe).unwrap();
    let d = Daemon::new(root.join("state"), translator(&root, "")).unwrap().installing(true);
    d.process(&app).unwrap();
    d.undo(&app).unwrap();
    let slot = std::fs::read_dir(root.join("state/apps")).unwrap().next().unwrap().unwrap().path();
    std::fs::remove_file(slot.join("undone")).unwrap();
    std::fs::write(slot.join("original"), b"in the way").unwrap();
    assert!(d.process(&app).is_err());
    assert_eq!(std::fs::read(&exe).unwrap(), before);
    std::fs::remove_file(slot.join("original")).unwrap();
    d.process(&app).unwrap();
    assert_eq!(kind(&std::fs::read(&exe).unwrap()), Kind::HasX86);
    d.undo(&app).unwrap();
    assert_eq!(std::fs::read(&exe).unwrap(), before);
    std::fs::remove_dir_all(root).unwrap();
}

/// The power goes right after the exchange, or right before it.
#[cfg(unix)]
#[test]
fn an_original_left_in_the_work_folder_is_kept() {
    use std::os::unix::fs::MetadataExt;
    let root = tmp("cut");
    let app = app(&root);
    let exe = app.join("Contents/MacOS/demo");
    let before = std::fs::read(&exe).unwrap();
    let d = Daemon::new(root.join("state"), translator(&root, "")).unwrap().installing(true);
    d.process(&app).unwrap();
    let slot = std::fs::read_dir(root.join("state/apps")).unwrap().next().unwrap().unwrap().path();
    let (work, original) = (slot.join("work/Demo.app"), slot.join("original/Demo.app"));
    let id = |p: &Path| std::fs::metadata(p).map(|m| format!("{} {}", m.dev(), m.ino())).unwrap();
    // after it: the app is the translated folder, the original still in `work`
    std::fs::create_dir_all(slot.join("work")).unwrap();
    std::fs::rename(&original, &work).unwrap();
    std::fs::write(slot.join("exchange"), id(&app)).unwrap();
    d.process(&app).unwrap();
    assert!(original.is_dir() && !work.exists());
    d.undo(&app).unwrap();
    assert_eq!(std::fs::read(&exe).unwrap(), before);
    // before it: `work` holds the translated folder, which is nobody's original
    std::fs::remove_file(slot.join("undone")).unwrap();
    std::fs::create_dir_all(&work).unwrap();
    std::fs::create_dir_all(slot.join("original")).unwrap();
    std::fs::write(slot.join("exchange"), id(&work)).unwrap();
    d.process(&app).unwrap();
    d.undo(&app).unwrap();
    assert_eq!(std::fs::read(&exe).unwrap(), before);
    std::fs::remove_dir_all(root).unwrap();
}

/// A helper that failed is translated later, by a newer translator: undo still brings back the app as it came.
#[cfg(unix)]
#[test]
fn translating_the_rest_later_keeps_the_first_original() {
    later(false);
    later(true);
}

#[cfg(unix)]
fn later(old_install: bool) {
    let root = tmp(&format!("later-{old_install}"));
    let app = app(&root);
    let (exe, helper) = (app.join("Contents/MacOS/demo"), put(&app, "Contents/Helpers/late", &thin(ARM, &[], &[])));
    let before = (std::fs::read(&exe).unwrap(), std::fs::read(&helper).unwrap());
    let run = |also: &str| Daemon::new(root.join("state"), translator(&root, also)).unwrap().installing(true).process(&app).unwrap();
    run("case \"$*\" in *'--name late'*) exit 3;; esac");
    assert_eq!((kind(&std::fs::read(&exe).unwrap()), kind(&std::fs::read(&helper).unwrap())), (Kind::HasX86, Kind::Arm64Only));
    if old_install {
        let slot = std::fs::read_dir(root.join("state/apps")).unwrap().next().unwrap().unwrap().path();
        std::fs::remove_file(slot.join("exchange")).unwrap();
    }
    run("");
    assert_eq!(kind(&std::fs::read(&helper).unwrap()), Kind::HasX86);
    Daemon::new(root.join("state"), root.join("m27aot")).unwrap().undo(&app).unwrap();
    assert!((std::fs::read(&exe).unwrap(), std::fs::read(&helper).unwrap()) == before);
    std::fs::remove_dir_all(root).unwrap();
}
