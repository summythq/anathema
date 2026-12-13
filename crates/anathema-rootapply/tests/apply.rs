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

/// The tree, payload and dslocal source the test applies.
fn fixture(work: &Path) -> (PathBuf, PathBuf, PathBuf) {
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

    put(&pay, "cache/System/Library/dyld/dyld_shared_cache_x86_64", b"patched");
    put(&pay, "aot/list.tsv", b"usr/local/aot/foo\tfoo.x86\r\nusr/libexec/init_featureflags\tinit_featureflags.x86\n\n");
    put(&pay, "aot/init_featureflags.x86", b"aot 27.3");
    put(&pay, "aot/foo.x86", b"aot");
    put(&pay, "aot/MenuBarAgent.app/Contents/Info.plist", b"info");
    put(&pay, "creds/user", b"alice\n");
    put(&pay, "creds/shd.b64", b"AQID\nBA==\n");
    put(&pay, "creds/kcpassword", b"kc");
    put(&pay, "Index.plist", b"idx");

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

    (tree, pay, ds)
}

#[test]
fn applies_like_apply_sh() {
    let work = tmpdir("t");
    let (tree, pay, ds) = fixture(&work);
    let ld = "System/Library/LaunchDaemons";
    let nd = "private/var/db/dslocal/nodes/Default";
    let base = work.join("base.jsonl");
    fs::write(&base, "{\"path\":\"/Library\",\"uid\":0,\"gid\":80,\"mode\":493,\"flags\":0,\"extra\":1}\n").unwrap();
    let mf = work.join("out.jsonl");
    let args: Vec<String> = [
        tree.to_str().unwrap(), pay.to_str().unwrap(), "--manifest", mf.to_str().unwrap(),
        "--base-manifest", base.to_str().unwrap(), "--dslocal-src", ds.to_str().unwrap(),
    ].iter().map(|s| s.to_string()).collect();
    anathema_rootapply::run(&args).unwrap();

    // renames, removals
    assert!(tree.join(format!("{ld}/com.apple.bluetoothd.plist.off")).exists());
    assert!(!tree.join(format!("{ld}/com.apple.bluetoothd.plist")).exists());
    assert!(!tree.join("private/var/db/.AppleSetupDone").exists());
    assert!(!tree.join("System/Library/dyld/dyld_shared_cache_x86_64.03").exists());
    assert_eq!(fs::read(tree.join("System/Library/dyld/dyld_shared_cache_x86_64")).unwrap(), b"patched");

    // _PanicOnCrash gone, still binary, order kept
    let (v, b) = load(&tree.join(format!("{ld}/com.apple.foo.plist")));
    assert!(b);
    assert_eq!(keys(&v), ["Label", "Z"]);

    // WindowServer stays XML with the five variables
    let (v, b) = load(&tree.join(format!("{ld}/com.apple.WindowServer.plist")));
    assert!(!b);
    let env = v.as_dictionary().unwrap().get("EnvironmentVariables").unwrap().as_dictionary().unwrap();
    assert_eq!(env.keys().cloned().collect::<Vec<_>>(), ["CA_DISABLE_DIRTY_REGIONS", "CA_DISABLE_BACKDROP_CACHE", "CA_DISABLE_WINDOW_FLATTENING", "CA_DISABLE_OCCLUSION_CULLING", "CA_ALWAYS_RENDER"]);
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
    assert!(fs::read_to_string(tree.join("usr/libexec/init_featureflags")).unwrap().ends_with("exit 0\n"));
    assert_eq!(fs::read(tree.join("usr/local/aot/foo")).unwrap(), b"aot");
    assert!(tree.join("System/Library/CoreServices/MenuBarAgent.app/Contents/Info.plist").exists());
    assert!(tree.join("Users/alice/Library/Application Support/com.apple.wallpaper/Store/Index.plist").exists());
    let (v, b) = load(&tree.join("Library/Preferences/com.apple.loginwindow.plist"));
    assert!(b);
    assert_eq!(v.as_dictionary().unwrap().get("autoLoginUser").unwrap().as_string(), Some("alice"));
    assert_eq!(v.as_dictionary().unwrap().get("MiniBuddyLaunch").unwrap().as_boolean(), Some(false));
    assert!(fs::read_to_string(tree.join("Library/LaunchDaemons/com.anathema.necp.plist")).unwrap().contains("net.necp.drop_management_level=0"));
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
    assert_eq!(m["/Users/alice"], (501, 20, 0o755));
    assert_eq!(m["/Users/alice/Library/Containers"], (501, 20, 0o700));
    assert_eq!(m["/Library/Preferences"].1, 80, "new dirs take the parent's group from the base manifest");
    assert_eq!(m["/usr/libexec/init_featureflags"], (0, 0, 0o755));
    assert_eq!(m["/private/etc/kcpassword"], (0, 0, 0o600));
    assert_eq!(m["/System/Library/dyld/dyld_shared_cache_x86_64"], (0, 0, 0o755));
    assert!(m.contains_key("/System/Library/CoreServices/UAUPlugins.off/ScreenTimeUAU.bundle"));
    assert!(m.contains_key("/System/Library/CoreServices/UAUPlugins.off/ScreenTimeUAU.bundle/Contents/file"));
    assert!(!m.contains_key("/System/Library/CoreServices/UAUPlugins/ScreenTimeUAU.bundle"));
    assert!(m.contains_key("/System/Library/LaunchDaemons/com.apple.bluetoothd.plist.off"));
    assert!(!m.contains_key("/private/var/db/.AppleSetupDone"));
    assert_eq!(m["/System/Library/CoreServices/MenuBarAgent.app/Contents/Info.plist"].0, 0);
    let _ = uuid;
    let _ = fs::remove_dir_all(&work);
}

fn dump(fs: &dyn anathema_vtree::ReadFs, key: &str, out: &mut Vec<(String, String)>) {
    use anathema_vtree::Kind;
    for n in fs.list(key).unwrap() {
        let k = anathema_vtree::join(key, &n);
        let st = fs.lstat(&k).unwrap();
        let what = match st.kind {
            Kind::Dir => "dir".to_string(),
            Kind::Symlink => format!("link {}", fs.read_link(&k).unwrap()),
            _ => format!("file {:?}", fs.read(&k).unwrap()),
        };
        out.push((k.clone(), what));
        if st.kind == Kind::Dir {
            dump(fs, &k, out);
        }
    }
}

/// The same payload applied to a directory and to an in-memory copy of it gives the same tree and the same manifest.
#[test]
fn vtree_matches_disk() {
    use anathema_vtree::{DiskFs, VTree};
    let work = tmpdir("v");
    // two copies of the fixture: the memory tree reads its files from the first, the disk run edits the second
    fs::create_dir_all(work.join("m")).unwrap();
    fs::create_dir_all(work.join("d")).unwrap();
    let (mtree, mpay, mds) = fixture(&work.join("m"));
    let (tree, pay, ds) = fixture(&work.join("d"));
    let base_text = "{\"path\":\"/Library\",\"uid\":0,\"gid\":80,\"mode\":493,\"flags\":0}\n";
    // the memory copy first: the disk run changes the host modes. The fixture locks a folder (0600) and a program
    // (0111) as Apple's tar does; a memory tree keeps those modes, a disk has to be opened up
    let nd = "/private/var/db/dslocal/nodes/Default";
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(mtree.join(nd.trim_start_matches('/')), fs::Permissions::from_mode(0o755)).unwrap();
        fs::set_permissions(mtree.join("usr/sbin/visudo"), fs::Permissions::from_mode(0o644)).unwrap();
    }
    let mut mem = VTree::from_fs(&DiskFs::new(&mtree)).unwrap();
    anathema_vtree::Fs::chmod(&mut mem, nd, 0o600);
    anathema_vtree::Fs::chmod(&mut mem, "/usr/sbin/visudo", 0o111);

    let mem_pay = VTree::from_fs(&DiskFs::new(&mpay)).unwrap();
    let mem_ds = VTree::from_fs(&DiskFs::new(&mds)).unwrap();
    let (mem_manifest, mem_n) = anathema_rootapply::apply(&mut mem, &mem_pay, Some(&mem_ds), anathema_rootapply::parse_base(base_text).unwrap(), true).unwrap();

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(tree.join(nd.trim_start_matches('/')), fs::Permissions::from_mode(0o600)).unwrap();
    }
    let mf = work.join("out.jsonl");
    let base = work.join("base.jsonl");
    fs::write(&base, base_text).unwrap();
    let args: Vec<String> = [tree.to_str().unwrap(), pay.to_str().unwrap(), "--manifest", mf.to_str().unwrap(), "--base-manifest", base.to_str().unwrap(), "--dslocal-src", ds.to_str().unwrap()].iter().map(|s| s.to_string()).collect();
    anathema_rootapply::run(&args).unwrap();

    // on a disk, opening up records the real mode of the program; a memory tree has it in the base manifest already
    let m2: String = fs::read_to_string(&mf).unwrap().lines().filter(|l| !l.contains("/usr/sbin/visudo")).map(|l| format!("{l}\n")).collect();
    let m1 = mem_manifest.clone();
    let (l1, l2): (Vec<&str>, Vec<&str>) = (m1.lines().collect(), m2.lines().collect());
    let only = |a: &[&str], b: &[&str]| a.iter().filter(|x| !b.contains(x)).map(|x| x.to_string()).collect::<Vec<_>>();
    assert_eq!((only(&l1, &l2), only(&l2, &l1)), (vec![], vec![]));
    assert_eq!(mem_n, mem_manifest.lines().count());
    assert_eq!(m1, m2);
    let (mut a, mut b) = (Vec::new(), Vec::new());
    dump(&DiskFs::new(&tree), "/", &mut a);
    dump(&mem, "/", &mut b);
    // the new user's record holds a random uuid and a time
    let skip = |v: Vec<(String, String)>| v.into_iter().filter(|(k, _)| !k.ends_with("/users/alice.plist")).collect::<Vec<_>>();
    assert_eq!(skip(a), skip(b));
    let _ = fs::remove_dir_all(&work);
}
