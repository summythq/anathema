// A host tree needs the host's symlinks (var -> private/var); Windows runs the script on the memory tree (backends.rs).
#![cfg(unix)]

use plist::{Dictionary, Value};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

fn tmpdir(tag: &str) -> PathBuf {
    let n = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let d = std::env::temp_dir().join(format!("rootapply-{tag}-{}-{n}", std::process::id()));
    fs::create_dir_all(&d).unwrap();
    d
}

fn put(root: &Path, rel: &str, data: &[u8]) {
    let p = root.join(rel);
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, data).unwrap();
}

fn dict(pairs: Vec<(&str, Value)>) -> Value {
    let mut d = Dictionary::new();
    for (k, v) in pairs {
        d.insert(k.to_string(), v);
    }
    Value::Dictionary(d)
}

fn strs(v: &[&str]) -> Value {
    Value::Array(v.iter().map(|s| Value::String(s.to_string())).collect())
}

fn bin(v: &Value) -> Vec<u8> {
    let mut o = Vec::new();
    v.to_writer_binary(&mut o).unwrap();
    o
}

fn xml(v: &Value) -> Vec<u8> {
    let mut o = Vec::new();
    v.to_writer_xml(&mut o).unwrap();
    o
}

fn load(p: &Path) -> (Value, bool) {
    let b = fs::read(p).unwrap();
    (Value::from_reader(std::io::Cursor::new(&b)).unwrap(), b.starts_with(b"bplist00"))
}

fn keys(v: &Value) -> Vec<String> {
    v.as_dictionary().unwrap().keys().cloned().collect()
}

fn names(v: &Value, key: &str) -> Vec<String> {
    v.as_dictionary().unwrap().get(key).unwrap().as_array().unwrap().iter().map(|x| x.as_string().unwrap().to_string()).collect()
}

/// user services moved aside for every account, as in guest/apply.sh
const USER_SERVICES_OFF: [&str; 8] = [
    "com.apple.identityservicesd",
    "com.apple.imagent",
    "com.apple.findmy.findmylocateagent",
    "com.apple.icloud.searchpartyuseragent",
    "com.apple.SoftwareUpdateNotificationManager",
    "com.apple.AirPlayUIAgent",
    "com.apple.sirittsd",
    "com.apple.mobilerepaird",
];

/// The libraries a 64-bit Mach-O is linked with (LC_LOAD_DYLIB), sorted.
fn dylibs(b: &[u8]) -> Vec<&str> {
    let u = |o: usize| u32::from_le_bytes(b[o..o + 4].try_into().unwrap()) as usize;
    let (mut at, mut v) = (32, Vec::new());
    for _ in 0..u(16) {
        if u(at) == 0xc {
            v.push(std::str::from_utf8(&b[at + u(at + 8)..at + u(at + 4)]).unwrap().trim_end_matches('\0'));
        }
        at += u(at + 4);
    }
    v.sort();
    v
}

const DOCK: &str = "System/Library/CoreServices/Dock.app/Contents/Resources/default.plist";

fn dock(apps: &[&str]) -> Value {
    let tile = |p: &&str| dict(vec![("tile-data", dict(vec![("file-data", dict(vec![("_CFURLString", Value::String(p.to_string())), ("_CFURLStringType", Value::Integer(0.into()))]))]))]);
    dict(vec![("persistent-apps", Value::Array(apps.iter().map(tile).collect()))])
}

/// Anathema.app is pinned once, only when it is installed, and a tree without the Dock's list still installs
#[test]
fn dock_pin_needs_the_app_and_the_list() {
    let work = tmpdir("dock");
    let pay = work.join("pay");
    put(&pay, "aot/list.tsv", b"");
    put(&pay, "aot/MenuBarAgent.app/Contents/Info.plist", b"info");
    put(&pay, "creds/user", b"alice\n");
    put(&pay, "creds/shd.b64", b"AQID\nBA==\n");
    put(&pay, "Index.plist", b"idx");
    let run = |tree: &Path| {
        let mf = tree.with_extension("jsonl");
        let args: Vec<String> = [tree.to_str().unwrap(), pay.to_str().unwrap(), "--manifest", mf.to_str().unwrap()].iter().map(|s| s.to_string()).collect();
        anathema_rootapply::run(&args).unwrap();
    };
    let stock = bin(&dock(&["/a.app", "/b.app"]));

    // no app, no entry
    let bare = work.join("bare");
    put(&bare, DOCK, &stock);
    run(&bare);
    assert_eq!(fs::read(bare.join(DOCK)).unwrap(), stock);

    put(&pay, "companion/Anathema.app/Contents/Info.plist", b"companion");
    put(&pay, "companion/build", b"0123abcd");
    // no default.plist is no error
    let none = work.join("none");
    fs::create_dir_all(&none).unwrap();
    run(&none);
    assert!(!none.join(DOCK).exists());

    // binary stays binary, and a second pass changes nothing
    let tree = work.join("tree");
    put(&tree, DOCK, &stock);
    run(&tree);
    let (v, b) = load(&tree.join(DOCK));
    assert!(b);
    assert_eq!(v, dock(&["/Applications/Anathema.app", "/a.app", "/b.app"]));
    let once = fs::read(tree.join(DOCK)).unwrap();
    run(&tree);
    assert_eq!(fs::read(tree.join(DOCK)).unwrap(), once);
    let _ = fs::remove_dir_all(&work);
}

#[test]
fn applies_like_apply_sh() {
    let work = tmpdir("t");
    let (tree, pay, ds) = (work.join("tree"), work.join("pay"), work.join("ds"));
    let ld = "System/Library/LaunchDaemons";
    let nd = "private/var/db/dslocal/nodes/Default";

    put(&tree, &format!("{ld}/com.apple.foo.plist"), &bin(&dict(vec![("Label", Value::String("foo".into())), ("_PanicOnCrash", Value::Boolean(true)), ("Z", Value::Integer(1.into()))])));
    put(&tree, &format!("{ld}/com.apple.WindowServer.plist"), &xml(&dict(vec![("Label", Value::String("ws".into())), ("EnvironmentVariables", dict(vec![("OLD", Value::String("x".into()))]))])));
    put(&tree, &format!("{ld}/com.apple.bluetoothd.plist"), &bin(&dict(vec![("Label", Value::String("bt".into()))])));
    fs::create_dir_all(tree.join("private/var/db")).unwrap();
    put(&tree, "private/var/db/.AppleSetupDone", b"");
    #[cfg(unix)]
    std::os::unix::fs::symlink("private/var", tree.join("var")).unwrap();
    put(&tree, &format!("{nd}/groups/admin.plist"), &bin(&dict(vec![("name", strs(&["admin"])), ("users", strs(&["root", "old"])), ("groupmembers", strs(&["abc"]))])));
    put(&tree, "System/Library/CoreServices/UAUPlugins/ScreenTimeUAU.bundle/Contents/file", b"x");
    put(&tree, "usr/libexec/init_featureflags", b"stock");
    put(&tree, "System/Library/dyld/dyld_shared_cache_x86_64", b"stock cache");
    put(&tree, "System/Library/dyld/dyld_shared_cache_x86_64.03", b"stock cache");
    fs::create_dir_all(tree.join("Library")).unwrap();
    let off = ["PerfPowerServices", "centaurid", "corerepaird", "iomfb_bics_daemon", "iomfb_fdr_loader", "appleh13camerad", "peakpowermanagerd", "endpointsecurity.endpointsecurityd", "security.xprotectd"];
    for j in off.iter().chain(&["ReportCrash.Root", "osanalytics.osanalyticshelper", "mobileassetd"]) {
        put(&tree, &format!("{ld}/com.apple.{j}.plist"), &bin(&dict(vec![("Label", Value::String(j.to_string()))])));
    }
    put(&tree, "System/Library/LaunchAgents/com.apple.ReportCrash.plist", b"x");
    put(&tree, "System/Library/LaunchAgents/com.apple.cmfsyncagent.plist", b"x");
    for j in USER_SERVICES_OFF {
        put(&tree, &format!("System/Library/LaunchAgents/{j}.plist"), b"x");
    }
    put(&tree, "System/Library/Audio/Plug-Ins/HAL/MacAudio.driver/Contents/Info.plist", b"x");

    put(&pay, "cache/System/Library/dyld/dyld_shared_cache_x86_64", b"patched");
    put(&pay, "aot/list.tsv", b"usr/local/aot/foo\tfoo.x86\r\nusr/libexec/init_featureflags\tinit_featureflags.x86\n\n");
    put(&pay, "aot/init_featureflags.x86", b"aot 27.3");
    put(&pay, "aot/foo.x86", b"aot");
    put(&pay, "aot/MenuBarAgent.app/Contents/Info.plist", b"info");
    put(&pay, "creds/user", b"alice\n");
    put(&pay, "creds/shd.b64", b"AQID\nBA==\n");
    // a test build (--test-autologin): kcpassword in the payload turns autologin on
    put(&pay, "creds/kcpassword", b"kc");
    put(&pay, "Index.plist", b"idx");
    // the companion app, and the Dock a new account is made with
    put(&pay, "companion/Anathema.app/Contents/Info.plist", b"companion");
    put(&pay, "companion/build", b"0123abcd");
    put(&tree, DOCK, &xml(&dock(&["/System/Applications/Apps.app", "/System/Applications/Messages.app"])));

    put(&ds, "users/_www.plist", &bin(&dict(vec![("name", strs(&["_www"])), ("uid", strs(&["70"]))])));
    put(&ds, "users/helper.plist", &bin(&dict(vec![("name", strs(&["helper"])), ("uid", strs(&["501"]))])));
    put(&ds, "groups/staff.plist", &bin(&dict(vec![("name", strs(&["staff"]))])));
    // The 27.3 root tar has dslocal's Default as 0600 and some binaries as 0111: the host user must still get in.
    put(&tree, "usr/sbin/visudo", b"x");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(tree.join("usr/sbin/visudo"), fs::Permissions::from_mode(0o111)).unwrap();
        fs::set_permissions(tree.join(nd), fs::Permissions::from_mode(0o600)).unwrap();
    }

    let base = work.join("base.jsonl");
    fs::write(&base, "{\"path\":\"/Library\",\"uid\":0,\"gid\":80,\"mode\":493,\"flags\":0,\"extra\":1}\n").unwrap();
    let mf = work.join("out.jsonl");
    let args: Vec<String> = [
        tree.to_str().unwrap(), pay.to_str().unwrap(), "--manifest", mf.to_str().unwrap(),
        "--base-manifest", base.to_str().unwrap(), "--dslocal-src", ds.to_str().unwrap(),
    ].iter().map(|s| s.to_string()).collect();
    anathema_rootapply::run(&args).unwrap();

    let (v, b) = load(&tree.join(DOCK));
    assert!(!b);
    assert_eq!(v, dock(&["/Applications/Anathema.app", "/System/Applications/Apps.app", "/System/Applications/Messages.app"]));

    // renames, removals
    assert!(tree.join(format!("{ld}/com.apple.bluetoothd.plist.off")).exists());
    assert!(!tree.join(format!("{ld}/com.apple.bluetoothd.plist")).exists());
    // Mac Catalyst programs find OpenCL's CPU engine: a library for them alone (platform 6), under the name opencl273 gave it
    let engine = fs::read(tree.join("System/iOSSupport/System/Library/Frameworks/OpenCL.framework/Libraries/libxldcpuengine.dylib")).unwrap();
    assert_eq!(engine[..8], [0xcf, 0xfa, 0xed, 0xfe, 7, 0, 0, 1]);
    assert!(engine.windows(12).any(|w| w == [0x32, 0, 0, 0, 0x20, 0, 0, 0, 6, 0, 0, 0]), "LC_BUILD_VERSION, Mac Catalyst");
    // the stub holds bluetoothd's name: an x86_64 program, the name launchd gives it is the one it listens on, not root
    let stub = fs::read(tree.join("usr/local/sbin/anathema-btstub")).unwrap();
    assert_eq!(stub[..8], [0xcf, 0xfa, 0xed, 0xfe, 7, 0, 0, 1]);
    let job = Value::from_file(tree.join(format!("{ld}/com.anathema.btstub.plist"))).unwrap();
    let job = job.as_dictionary().unwrap();
    assert_eq!(job["ProgramArguments"].as_array().unwrap()[0].as_string(), Some("/usr/local/sbin/anathema-btstub"));
    assert_eq!(job["UserName"].as_string(), Some("nobody"));
    // the two CoreBluetooth names too: IOBluetooth waits for the first state message for ever
    let services: Vec<&String> = job["MachServices"].as_dictionary().unwrap().keys().collect();
    assert_eq!(services, ["general", "le.att", "classic"].map(|n| format!("com.apple.server.bluetooth.{n}.xpc")).iter().collect::<Vec<_>>());
    for n in services {
        let c = [n.as_bytes(), b"\0"].concat();
        assert!(stub.windows(c.len()).any(|w| w == c), "{n}");
    }
    // so does the one behind softwareupdated, which itself stays off. It must never be able to start an update: it's
    // linked with these four libraries and nothing that installs, downloads or runs anything
    let stub = fs::read(tree.join("usr/local/sbin/anathema-sustub")).unwrap();
    assert_eq!(stub[..8], [0xcf, 0xfa, 0xed, 0xfe, 7, 0, 0, 1]);
    assert_eq!(dylibs(&stub), [
        "/System/Library/Frameworks/CoreFoundation.framework/Versions/A/CoreFoundation",
        "/System/Library/Frameworks/Foundation.framework/Versions/C/Foundation",
        "/usr/lib/libSystem.B.dylib",
        "/usr/lib/libobjc.A.dylib",
    ]);
    let job = Value::from_file(tree.join(format!("{ld}/com.anathema.sustub.plist"))).unwrap();
    let job = job.as_dictionary().unwrap();
    assert_eq!(job["ProgramArguments"].as_array().unwrap()[0].as_string(), Some("/usr/local/sbin/anathema-sustub"));
    assert_eq!(job["UserName"].as_string(), Some("nobody"));
    let services: Vec<&String> = job["MachServices"].as_dictionary().unwrap().keys().collect();
    assert_eq!(services, ["com.apple.softwareupdated", "com.apple.softwareupdated.OSUpdate"]);
    for s in services {
        let c = [b"\0", s.as_bytes(), b"\0"].concat();
        assert!(stub.windows(c.len()).any(|w| w == c), "{s}");
    }
    let switched_off = Value::from_file(tree.join("private/var/db/com.apple.xpc.launchd/disabled.plist")).unwrap();
    for j in ["com.apple.softwareupdated", "com.apple.mobile.softwareupdated"] {
        assert_eq!(switched_off.as_dictionary().unwrap()[j].as_boolean(), Some(true), "{j}");
    }
    assert!(!tree.join("private/var/db/.AppleSetupDone").exists());
    assert!(!tree.join("System/Library/dyld/dyld_shared_cache_x86_64.03").exists());
    assert_eq!(fs::read(tree.join("System/Library/dyld/dyld_shared_cache_x86_64")).unwrap(), b"patched");

    // the desktop fixes of apply.sh: crash reporters stay, hardware a PC lacks goes off, bootfix is installed
    for j in off {
        assert!(tree.join(format!("{ld}/com.apple.{j}.plist.off")).exists(), "{j} still on");
    }
    assert!(tree.join(format!("{ld}/com.apple.ReportCrash.Root.plist")).exists());
    assert!(tree.join(format!("{ld}/com.apple.osanalytics.osanalyticshelper.plist")).exists());
    // dictionaries, voices, Siri's and the trust store's updates come through it
    assert!(tree.join(format!("{ld}/com.apple.mobileassetd.plist")).exists());
    assert!(tree.join("System/Library/LaunchAgents/com.apple.ReportCrash.plist").exists());
    // left on, it stops the menu bar clock
    assert!(tree.join("System/Library/LaunchAgents/com.apple.cmfsyncagent.plist.off").exists());
    assert!(!tree.join("System/Library/LaunchAgents/com.apple.cmfsyncagent.plist").exists());
    // off for every account, nothing kept per user; siriactionsd stays on (AnathemaSandbox enforces its profile)
    assert!(!tree.join("System/Library/LaunchAgents/com.apple.siriactionsd.plist.off").exists());
    for j in USER_SERVICES_OFF {
        assert!(tree.join(format!("System/Library/LaunchAgents/{j}.plist.off")).exists(), "{j}");
        assert!(!tree.join(format!("System/Library/LaunchAgents/{j}.plist")).exists(), "{j}");
        let sh = include_str!("../../../tools/m27/r273/pipeline/guest/apply.sh");
        assert!(sh.contains(j), "{j} is not in guest/apply.sh");
    }
    assert!(!tree.join("private/var/db/com.apple.xpc.launchd/disabled.501.plist").exists());
    assert!(tree.join("System/Library/Audio/Plug-Ins/HAL/MacAudio.driver.disabled-by-anathema/Contents/Info.plist").exists());
    assert!(!tree.join("System/Library/Audio/Plug-Ins/HAL/MacAudio.driver").exists());
    let sh = fs::read_to_string(tree.join("usr/local/sbin/anathema-bootfix")).unwrap();
    assert!(sh.starts_with("#!/bin/sh\n") && !sh.contains('\r'));
    assert!(fs::read_to_string(tree.join("Library/LaunchDaemons/com.anathema.bootfix.plist")).unwrap().contains("com.anathema.bootfix"));

    // _PanicOnCrash gone, still binary, order kept
    let (v, b) = load(&tree.join(format!("{ld}/com.apple.foo.plist")));
    assert!(b);
    assert_eq!(keys(&v), ["Label", "Z"]);

    // WindowServer stays XML with its two variables
    let (v, b) = load(&tree.join(format!("{ld}/com.apple.WindowServer.plist")));
    assert!(!b);
    let env = v.as_dictionary().unwrap().get("EnvironmentVariables").unwrap().as_dictionary().unwrap();
    assert_eq!(env.keys().cloned().collect::<Vec<_>>(), ["CA_DISABLE_OCCLUSION_CULLING", "CA_DISABLE_WINDOW_FLATTENING"]);
    assert_eq!(keys(&v), ["Label", "EnvironmentVariables"]);

    // user record
    let (v, b) = load(&tree.join(format!("{nd}/users/alice.plist")));
    assert!(b);
    assert_eq!(keys(&v), ["generateduid", "name", "uid", "gid", "shell", "realname", "home", "accountPolicyData", "ShadowHashData", "authentication_authority", "passwd"]);
    let shd = v.as_dictionary().unwrap().get("ShadowHashData").unwrap().as_array().unwrap();
    assert_eq!(shd[0].as_data().unwrap(), &[1, 2, 3, 4]);
    assert_eq!(names(&v, "uid"), ["501"]);
    assert_eq!(names(&v, "passwd"), ["********"]);
    let uuid = &names(&v, "generateduid")[0];
    assert_eq!(uuid.len(), 36);

    // dslocal copy rules
    assert!(tree.join(format!("{nd}/users/_www.plist")).exists());
    assert!(!tree.join(format!("{nd}/users/helper.plist")).exists());
    assert!(tree.join(format!("{nd}/groups/staff.plist")).exists());

    // admin group
    let (v, _) = load(&tree.join(format!("{nd}/groups/admin.plist")));
    assert_eq!(names(&v, "users"), ["root", "alice"]);
    assert!(names(&v, "groupmembers").is_empty());

    // other outputs
    // the aot step installs the 27.3 build first, then fix273c moves it to .real behind the wrapper
    assert_eq!(fs::read(tree.join("usr/libexec/init_featureflags.real")).unwrap(), b"aot 27.3");
    let ff = fs::read_to_string(tree.join("usr/libexec/init_featureflags")).unwrap();
    assert!(ff.contains("/usr/local/sbin/anathema-datavol early\n") && ff.ends_with("exit 0\n"));
    assert_eq!(fs::read(tree.join("usr/local/aot/foo")).unwrap(), b"aot");
    assert!(tree.join("System/Library/CoreServices/MenuBarAgent.app/Contents/Info.plist").exists());
    // the first account and the folder new accounts are copied from get the same still picture
    for h in ["Users/alice", "Library/User Template/Non_localized"] {
        assert_eq!(fs::read(tree.join(h).join("Library/Application Support/com.apple.wallpaper/Store/Index.plist")).unwrap(), b"idx", "{h}");
    }
    let (v, b) = load(&tree.join("Library/Preferences/com.apple.loginwindow.plist"));
    assert!(b);
    assert_eq!(v.as_dictionary().unwrap().get("autoLoginUser").unwrap().as_string(), Some("alice"));
    assert_eq!(v.as_dictionary().unwrap().get("MiniBuddyLaunch").unwrap().as_boolean(), Some(false));
    assert_eq!(v.as_dictionary().unwrap().get("autoLoginUserScreenLocked").unwrap().as_boolean(), Some(false));
    assert_eq!(fs::read(tree.join("private/etc/kcpassword")).unwrap(), b"kc");
    // the login window has no screen saver; a session keeps macOS's own idle time, its saver is the only idle lock
    let (v, _) = load(&tree.join("Library/Preferences/com.apple.screensaver.plist"));
    assert_eq!(v.as_dictionary().unwrap().get("loginWindowIdleTime").unwrap().as_signed_integer(), Some(0));
    assert!(!v.as_dictionary().unwrap().contains_key("idleTime"));
    assert!(!tree.join("Users/alice/Library/Preferences/ByHost").exists());
    assert!(fs::read_to_string(tree.join("Library/LaunchDaemons/com.anathema.necp.plist")).unwrap().contains("net.necp.drop_management_level=0"));
    let da = Value::from_file(tree.join("Library/Preferences/SystemConfiguration/com.apple.DiskArbitration.diskarbitrationd.plist")).unwrap();
    assert_eq!(da.as_dictionary().unwrap().get("DADisableUnreadableNotification").unwrap().as_boolean(), Some(true));
    // the answer dasd would store itself after Apple's Sandbox refused its question (else dasd and cloudd wait for good)
    let das: plist::Value = plist::from_bytes(&fs::read(tree.join("private/var/root/Library/Preferences/com.apple.duetactivityscheduler.plist")).unwrap()).unwrap();
    assert_eq!(das.as_dictionary().unwrap().get("pluggedInPredictionInterval").unwrap().as_real(), Some(0.0));
    assert!(fs::read_to_string(tree.join("Library/Preferences/FeatureFlags/Domain/FuseBoard.plist")).unwrap().contains("<key>enable_skybridge</key>"));
    // hybridsearchd's job is off only when all three of its features are
    let glp: plist::Value = plist::from_file(tree.join("Library/Preferences/FeatureFlags/Domain/GenerativeLearningPlatform.plist")).unwrap();
    for k in ["PlatformDaemons", "ObservationIndexing", "MailIndexing"] {
        assert_eq!(glp.as_dictionary().unwrap()[k].as_dictionary().unwrap()["Enabled"].as_boolean(), Some(false), "{k}");
    }
    let moved = tree.join("System/Library/CoreServices/UAUPlugins.off/ScreenTimeUAU.bundle/Contents/file");
    assert!(moved.exists());
    assert!(!tree.join("System/Library/CoreServices/UAUPlugins/ScreenTimeUAU.bundle").exists());

    // manifest
    let text = fs::read_to_string(&mf).unwrap();
    let mut m: HashMap<String, (u64, u64, u64)> = HashMap::new();
    let mut order = Vec::new();
    for l in text.lines() {
        let j: serde_json::Value = serde_json::from_str(l).unwrap();
        let g = |k: &str| j[k].as_u64().unwrap();
        order.push(j["path"].as_str().unwrap().to_string());
        m.insert(j["path"].as_str().unwrap().to_string(), (g("uid"), g("gid"), g("mode")));
    }
    let mut sorted = order.clone();
    sorted.sort();
    assert_eq!(order, sorted);
    let n = format!("/{nd}");
    #[cfg(unix)]
    {
        // the real modes survive the host's u+rwx opening up
        assert_eq!(m[&n], (0, 0, 0o600));
        assert_eq!(m["/usr/sbin/visudo"], (0, 0, 0o111));
    }
    assert_eq!(m[&format!("{n}/users/alice.plist")], (0, 0, 0o600));
    // the first account's home as macOS 27.3 makes one: the other accounts reach Public and nothing else
    for (p, mode) in [
        ("", 0o750),
        ("/Desktop", 0o700),
        ("/Documents", 0o700),
        ("/Downloads", 0o700),
        ("/Library", 0o700),
        ("/Library/Application Support", 0o755),
        ("/Library/Caches", 0o700),
        ("/Library/Compositions", 0o700),
        ("/Library/Containers", 0o700),
        ("/Library/Daemon Containers", 0o700),
        ("/Library/Favorites", 0o700),
        ("/Library/Group Containers", 0o700),
        ("/Library/Input Methods", 0o700),
        ("/Library/Preferences", 0o700),
        ("/Movies", 0o700),
        ("/Music", 0o700),
        ("/Pictures", 0o700),
        ("/Public", 0o755),
        ("/Public/Drop Box", 0o733),
        ("/Library/.localized", 0o644),
        ("/Pictures/.localized", 0o644),
        ("/Public/Drop Box/.localized", 0o644),
    ] {
        assert_eq!(m[&format!("/Users/alice{p}")], (501, 20, mode), "~{p}");
        assert!(tree.join(format!("Users/alice{p}")).exists(), "~{p}");
    }
    assert_eq!(m["/Library/Preferences"].1, 80, "new dirs take the parent's group from the base manifest");
    assert_eq!(m["/usr/libexec/init_featureflags"], (0, 0, 0o755));
    assert_eq!(m["/usr/local/sbin/anathema-bootfix"], (0, 0, 0o755));
    assert_eq!(m["/usr/local/sbin/anathema-datavol"], (0, 0, 0o755));
    assert_eq!(m["/Library/LaunchDaemons/com.anathema.bootfix.plist"], (0, 0, 0o644));
    assert_eq!(m["/private/etc/kcpassword"], (0, 0, 0o600));
    assert_eq!(m["/Library/Preferences/com.apple.screensaver.plist"], (0, 0, 0o644));
    assert_eq!(m["/System/Library/dyld/dyld_shared_cache_x86_64"], (0, 0, 0o755));
    assert!(m.contains_key("/System/Library/CoreServices/UAUPlugins.off/ScreenTimeUAU.bundle"));
    assert!(m.contains_key("/System/Library/CoreServices/UAUPlugins.off/ScreenTimeUAU.bundle/Contents/file"));
    assert!(!m.contains_key("/System/Library/CoreServices/UAUPlugins/ScreenTimeUAU.bundle"));
    assert!(m.contains_key("/System/Library/LaunchDaemons/com.apple.bluetoothd.plist.off"));
    assert_eq!(m["/usr/local/sbin/anathema-btstub"], (0, 0, 0o755));
    let clcat = "/System/iOSSupport/System/Library/Frameworks/OpenCL.framework";
    for p in [clcat.to_string(), format!("{clcat}/Libraries"), format!("{clcat}/Libraries/libxldcpuengine.dylib")] {
        assert_eq!(m[p.as_str()], (0, 0, 0o755), "{p}");
    }
    assert_eq!(m["/System/Library/LaunchDaemons/com.anathema.btstub.plist"], (0, 0, 0o644));
    assert_eq!(m["/usr/local/sbin/anathema-sustub"], (0, 0, 0o755));
    assert_eq!(m["/System/Library/LaunchDaemons/com.anathema.sustub.plist"], (0, 0, 0o644));
    assert!(!m.contains_key("/private/var/db/.AppleSetupDone"));
    assert_eq!(m["/System/Library/CoreServices/MenuBarAgent.app/Contents/Info.plist"].0, 0);
    let _ = uuid;
    let _ = fs::remove_dir_all(&work);
}

/// a shipped build (no creds/kcpassword): nothing logs the user in, and what an earlier apply or a donor left is taken out
#[test]
fn no_autologin_without_kcpassword() {
    let work = tmpdir("nokc");
    let (tree, pay) = (work.join("tree"), work.join("pay"));
    let ll = "Library/Preferences/com.apple.loginwindow.plist";

    // a tree that was applied as a test build before, with an unrelated loginwindow key that must survive
    put(&tree, ll, &bin(&dict(vec![
        ("autoLoginUser", Value::String("bob".into())),
        ("autoLoginUserScreenLocked", Value::Boolean(false)),
        ("SHOWFULLNAME", Value::Boolean(true)),
    ])));
    put(&tree, "private/etc/kcpassword", b"stale");
    #[cfg(unix)]
    std::os::unix::fs::symlink("private/etc", tree.join("etc")).unwrap();

    put(&pay, "aot/list.tsv", b"");
    put(&pay, "aot/MenuBarAgent.app/Contents/Info.plist", b"info");
    put(&pay, "creds/user", b"alice\n");
    put(&pay, "creds/shd.b64", b"AQID\nBA==\n");
    put(&pay, "Index.plist", b"idx");
    assert!(!pay.join("creds/kcpassword").exists());

    let mf = work.join("out.jsonl");
    let args: Vec<String> = [tree.to_str().unwrap(), pay.to_str().unwrap(), "--manifest", mf.to_str().unwrap()].iter().map(|s| s.to_string()).collect();
    anathema_rootapply::run(&args).unwrap();

    let (v, b) = load(&tree.join(ll));
    assert!(b);
    let d = v.as_dictionary().unwrap();
    assert!(d.get("autoLoginUser").is_none(), "a stale autoLoginUser survived");
    assert!(d.get("autoLoginUserScreenLocked").is_none(), "autoLoginUserScreenLocked was left or written");
    assert_eq!(d.get("SHOWFULLNAME").unwrap().as_boolean(), Some(true));
    assert_eq!(d.get("MiniBuddyLaunch").unwrap().as_boolean(), Some(false));
    assert!(!tree.join("private/etc/kcpassword").exists(), "a stale kcpassword survived");
    assert!(!fs::read_to_string(&mf).unwrap().contains("kcpassword"));

    // the password still goes into the user record, so the login window accepts it
    let (v, _) = load(&tree.join("private/var/db/dslocal/nodes/Default/users/alice.plist"));
    assert_eq!(v.as_dictionary().unwrap().get("ShadowHashData").unwrap().as_array().unwrap()[0].as_data().unwrap(), &[1, 2, 3, 4]);
    assert_eq!(names(&v, "passwd"), ["********"]);

    // and a fresh tree with no loginwindow file at all gets no autologin keys either
    let (tree2, mf2) = (work.join("tree2"), work.join("out2.jsonl"));
    fs::create_dir_all(&tree2).unwrap();
    let args: Vec<String> = [tree2.to_str().unwrap(), pay.to_str().unwrap(), "--manifest", mf2.to_str().unwrap()].iter().map(|s| s.to_string()).collect();
    anathema_rootapply::run(&args).unwrap();
    let (v, _) = load(&tree2.join(ll));
    assert!(v.as_dictionary().unwrap().get("autoLoginUser").is_none());
    assert!(v.as_dictionary().unwrap().get("autoLoginUserScreenLocked").is_none());
    assert!(!tree2.join("private/etc/kcpassword").exists());
    let _ = fs::remove_dir_all(&work);
}

/// Find My's services call into SPMirrorEntities: they are on only in a build that has it.
#[test]
fn find_my_is_on_with_its_framework() {
    let work = tmpdir("findmy");
    let pay = work.join("pay");
    let fw = "System/Library/PrivateFrameworks/SPMirrorEntities.framework/Versions/A/SPMirrorEntities";
    let jobs = ["LaunchDaemons/com.apple.icloud.searchpartyd", "LaunchAgents/com.apple.icloud.searchpartyuseragent"];
    put(&pay, "aot/sp.x86", b"translated");
    put(&pay, "aot/MenuBarAgent.app/Contents/Info.plist", b"info");
    put(&pay, "creds/user", b"alice\n");
    put(&pay, "creds/shd.b64", b"AQID\nBA==\n");
    put(&pay, "Index.plist", b"idx");
    for (list, on) in [(String::new(), false), (format!("{fw}\tsp.x86\n"), true)] {
        put(&pay, "aot/list.tsv", list.as_bytes());
        let tree = work.join(format!("tree-{on}"));
        for j in jobs {
            put(&tree, &format!("System/Library/{j}.plist"), &bin(&dict(vec![("Label", Value::String(j.into()))])));
        }
        let args: Vec<String> = [tree.to_str().unwrap(), pay.to_str().unwrap(), "--manifest", work.join("m.jsonl").to_str().unwrap()].iter().map(|s| s.to_string()).collect();
        anathema_rootapply::run(&args).unwrap();
        assert_eq!(tree.join(fw).exists(), on);
        for j in jobs {
            assert_eq!(tree.join(format!("System/Library/{j}.plist")).exists(), on, "{j}");
        }
    }
    let _ = fs::remove_dir_all(&work);
}

/// Every build with the Metal layer in its assets: the Vulkan package at / (its /Library/Anathema/Vulkan part and the
/// loader's manifests in /usr/local/share/vulkan) and the Metal bundle, root-owned, with IOPresentment still off (fix39)
/// unless the payload is a --gpu one (gpu/iop). Folders the system already has keep their owner and mode.
#[test]
fn metal_layer_in_every_build_fix39_only_without_gpu() {
    let work = tmpdir("metal");
    let (pkg, pay) = (work.join("pkg"), work.join("pay"));
    put(&pkg, "Library/Anathema/Vulkan/lib/libvulkan.1.dylib", b"loader");
    put(&pkg, "Library/Anathema/Vulkan/LICENSES/mesa-license.rst", b"mit");
    put(&pkg, "usr/local/share/vulkan/icd.d/anathema_venus_icd.x86_64.json", b"{}");
    fs::create_dir_all(pkg.join("usr/local/lib")).unwrap();
    std::os::unix::fs::symlink("/Library/Anathema/Vulkan/lib/libvulkan.1.dylib", pkg.join("usr/local/lib/libvulkan.dylib")).unwrap();
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(pkg.join("Library/Anathema/Vulkan/lib/libvulkan.1.dylib"), fs::Permissions::from_mode(0o755)).unwrap();
        fs::set_permissions(pkg.join("Library"), fs::Permissions::from_mode(0o700)).unwrap();
    }
    fs::create_dir_all(pay.join("gpu")).unwrap();
    // build-vulkan.sh's own tar line (GNU tar), uncompressed as payload::metal_layer leaves it; a Mac's own tar would
    // write extended headers, which no real layer has
    let bsd = String::from_utf8_lossy(&std::process::Command::new("tar").arg("--version").output().unwrap().stdout).contains("bsdtar");
    let format: &[&str] = if bsd { &["--format=ustar"] } else { &[] };
    let st = std::process::Command::new("tar").env("COPYFILE_DISABLE", "1").args(format).args(["-C", pkg.to_str().unwrap(), "--owner=0", "--group=0", "--numeric-owner", "-cf"]).arg(pay.join("gpu/vulkan.tar")).arg(".").status().unwrap();
    assert!(st.success());
    put(&pay, "gpu/AnathemaMetal.bundle/Contents/Info.plist", b"info");
    put(&pay, "gpu/AnathemaMetal.bundle/Contents/MacOS/AnathemaMetal", b"gate");
    put(&pay, "aot/list.tsv", b"");
    put(&pay, "aot/MenuBarAgent.app/Contents/Info.plist", b"info");
    put(&pay, "creds/user", b"alice\n");
    put(&pay, "creds/shd.b64", b"AQID\nBA==\n");
    put(&pay, "Index.plist", b"idx");

    put(&pay, "firmware/0/dir", b"/private/var/db/anathema/firmware");
    put(&pay, "firmware/0/files/iwlwifi-cc-a0-77.ucode", b"intel");
    put(&pay, "firmware/1/dir", b"/private/var/db/other");
    put(&pay, "firmware/1/files/second.bin", b"second");
    let cd = "Library/Preferences/com.apple.CoreDisplay.plist";
    for gpu in [false, true] {
        if gpu {
            put(&pay, "gpu/iop", b"");
        }
        let tree = work.join(format!("tree-{gpu}"));
        fs::create_dir_all(tree.join("Library")).unwrap();
        let ws = "System/Library/LaunchDaemons/com.apple.WindowServer.plist";
        put(&tree, ws, &xml(&dict(vec![("Label", Value::String("ws".into()))])));
        let base = work.join("base.jsonl");
        fs::write(&base, "{\"path\":\"/Library\",\"uid\":0,\"gid\":80,\"mode\":493,\"flags\":0,\"extra\":1}\n").unwrap();
        let mf = work.join(format!("out-{gpu}.jsonl"));
        let args: Vec<String> = [tree.to_str().unwrap(), pay.to_str().unwrap(), "--manifest", mf.to_str().unwrap(), "--base-manifest", base.to_str().unwrap()].iter().map(|s| s.to_string()).collect();
        anathema_rootapply::run(&args).unwrap();

        assert_eq!(fs::read(tree.join("Library/Anathema/Vulkan/lib/libvulkan.1.dylib")).unwrap(), b"loader");
        assert_eq!(fs::read(tree.join("usr/local/share/vulkan/icd.d/anathema_venus_icd.x86_64.json")).unwrap(), b"{}");
        assert_eq!(fs::read_link(tree.join("usr/local/lib/libvulkan.dylib")).unwrap(), Path::new("/Library/Anathema/Vulkan/lib/libvulkan.1.dylib"));
        assert_eq!(fs::read(tree.join("System/Library/Extensions/AnathemaMetal.bundle/Contents/MacOS/AnathemaMetal")).unwrap(), b"gate");
        let m: HashMap<String, serde_json::Value> = fs::read_to_string(&mf).unwrap().lines().map(|l| {
            let v: serde_json::Value = serde_json::from_str(l).unwrap();
            (v["path"].as_str().unwrap().to_string(), v)
        }).collect();
        let e = |p: &str| m.get(p).unwrap_or_else(|| panic!("{p} not in the manifest"));
        assert_eq!((e("/Library/Anathema/Vulkan/lib/libvulkan.1.dylib")["uid"].as_u64(), e("/Library/Anathema/Vulkan/lib/libvulkan.1.dylib")["mode"].as_u64().map(|m| m & 0o7777)), (Some(0), Some(0o755)));
        assert_eq!(e("/usr/local/share/vulkan/icd.d/anathema_venus_icd.x86_64.json")["uid"].as_u64(), Some(0));
        assert_eq!(e("/System/Library/Extensions/AnathemaMetal.bundle/Contents/MacOS/AnathemaMetal")["mode"].as_u64().map(|m| m & 0o7777), Some(0o755));
        assert_eq!(fs::read(tree.join("private/var/db/other/second.bin")).unwrap(), b"second");
        let fw = "/private/var/db/anathema/firmware";
        assert_eq!(fs::read(tree.join("private/var/db/anathema/firmware/iwlwifi-cc-a0-77.ucode")).unwrap(), b"intel");
        for (p, mode) in [(fw.to_string(), 0o755), (format!("{fw}/iwlwifi-cc-a0-77.ucode"), 0o644)] {
            assert_eq!((e(&p)["uid"].as_u64(), e(&p)["mode"].as_u64().map(|m| m & 0o7777)), (Some(0), Some(mode)), "only root writes there: {p}");
        }
        // the package's own /Library entry (0700 here) does not change the system's folder
        if let Some(l) = m.get("/Library") {
            assert_eq!((l["gid"].as_u64(), l["mode"].as_u64().map(|m| m & 0o7777)), (Some(80), Some(0o755)), "/Library changed: {l}");
        }
        // window flattening is off in every image: a --gpu one can start without its card
        let (v, _) = load(&tree.join(ws));
        let env = v.as_dictionary().unwrap().get("EnvironmentVariables").unwrap().as_dictionary().unwrap();
        assert!(env.contains_key("CA_DISABLE_WINDOW_FLATTENING"), "gpu {gpu}");
        if gpu {
            assert!(!tree.join(cd).exists(), "--gpu: fix39 written");
        } else {
            let (v, _) = load(&tree.join(cd));
            assert_eq!(v.as_dictionary().unwrap().get("useIOP").and_then(|v| v.as_boolean()), Some(false), "fix39 left out without --gpu");
        }
    }
    let _ = fs::remove_dir_all(&work);
}
