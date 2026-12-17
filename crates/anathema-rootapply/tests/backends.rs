//! The memory tree must give what the host tree gives: the same names, kinds, link targets, contents, hard links and
//! recorded owners and modes, for the real script (`apply`) and for random sequences of edits.

#[cfg(unix)]
use anathema_rootapply::tree::{join, Content};
use anathema_rootapply::tree::{Data, MemFs, Meta, Node, Tree};
use anathema_rootapply::{apply, Fixed};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("anathema-rootapply-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

#[derive(Clone)]
enum E {
    D,
    F(&'static [u8]),
    /// another name of the file at this key
    H(&'static str),
    L(&'static str),
}

const PANIC_PLIST: &[u8] = b"<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<plist version=\"1.0\"><dict><key>Label</key><string>x</string><key>_PanicOnCrash</key><true/></dict></plist>\n";
const PLAIN_PLIST: &[u8] = b"<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<plist version=\"1.0\"><dict><key>Label</key><string>y</string></dict></plist>\n";
const ADMIN: &[u8] = b"<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<plist version=\"1.0\"><dict><key>name</key><array><string>admin</string></array><key>users</key><array><string>someone</string></array></dict></plist>\n";

/// A small root with what the script looks for, plus the awkward cases: symlinks (relative, absolute, to folders
/// and through other links), hard links, names a Windows host refuses.
fn fixture() -> Vec<(&'static str, E)> {
    use E::*;
    vec![
        ("/System", D),
        ("/System/Library", D),
        ("/System/Library/dyld", D),
        ("/System/Library/dyld/dyld_shared_cache_x86_64", F(b"stock cache")),
        ("/System/Library/dyld/dyld_shared_cache_x86_64.01", F(b"stock cache 1")),
        ("/System/Library/LaunchDaemons", D),
        ("/System/Library/LaunchDaemons/com.apple.bluetoothd.plist", F(PLAIN_PLIST)),
        ("/System/Library/LaunchDaemons/com.apple.analyticsd.plist", F(PLAIN_PLIST)),
        ("/System/Library/LaunchDaemons/com.apple.panics.plist", F(PANIC_PLIST)),
        ("/System/Library/LaunchDaemons/com.apple.alias.plist", L("/System/Library/LaunchDaemons/com.apple.panics.plist")),
        ("/System/Library/LaunchDaemons/com.apple.WindowServer.plist", F(PANIC_PLIST)),
        ("/System/Library/LaunchDaemons/com.apple.mediaremoted.plist", F(PLAIN_PLIST)),
        ("/System/Library/LaunchAgents", D),
        ("/System/Library/LaunchAgents/com.apple.ReportCrash.Self.plist", F(PLAIN_PLIST)),
        ("/System/Library/LaunchAgents/com.apple.mediaremoteagent.plist", F(PLAIN_PLIST)),
        ("/System/Library/CoreServices", D),
        ("/System/Library/CoreServices/UAUPlugins", D),
        ("/System/Library/CoreServices/UAUPlugins/ScreenTimeUAU.bundle", D),
        ("/System/Library/CoreServices/UAUPlugins/ScreenTimeUAU.bundle/Info.plist", F(PLAIN_PLIST)),
        ("/System/Library/CoreServices/KeyboardSetupAssistant.app", D),
        ("/System/Library/CoreServices/KeyboardSetupAssistant.app/Contents", D),
        ("/System/Library/CoreServices/KeyboardSetupAssistant.app/Contents/x", F(b"ksa")),
        ("/System/Library/Audio", D),
        ("/System/Library/Audio/Plug-Ins", D),
        ("/System/Library/Audio/Plug-Ins/HAL", D),
        ("/System/Library/Audio/Plug-Ins/HAL/BTAudioHALPlugin.driver", D),
        ("/System/Library/Audio/Plug-Ins/HAL/BTAudioHALPlugin.driver/Contents", D),
        ("/System/Library/Audio/Plug-Ins/HAL/BTAudioHALPlugin.driver/Contents/bin", F(b"bt")),
        ("/System/Installation", D),
        ("/private", D),
        ("/private/etc", D),
        ("/private/var", D),
        ("/private/var/db", D),
        ("/private/var/db/.AppleSetupDone", F(b"")),
        ("/private/var/db/dslocal", D),
        ("/private/var/db/dslocal/nodes", D),
        ("/private/var/db/dslocal/nodes/Default", D),
        ("/private/var/db/dslocal/nodes/Default/groups", D),
        ("/private/var/db/dslocal/nodes/Default/groups/admin.plist", F(ADMIN)),
        ("/private/var/db/dslocal/nodes/Default/users", D),
        ("/var", L("private/var")),
        ("/etc", L("private/etc")),
        ("/tmp", L("private/tmp")),
        ("/Library", D),
        ("/Library/Preferences", D),
        ("/usr", D),
        ("/usr/libexec", D),
        ("/usr/libexec/init_featureflags", F(b"arm64 featureflags")),
        ("/usr/bin", D),
        ("/usr/bin/tool", F(b"arm64 tool")),
        ("/usr/bin/a", F(b"shared")),
        ("/usr/bin/b", H("/usr/bin/a")),
        ("/usr/bin/upward", L("../../System/Library/CoreServices")),
        ("/usr/bin/loop1", L("loop2")),
        ("/usr/bin/loop2", L("loop1")),
        ("/usr/share", D),
        ("/usr/share/ttk::button.ntcl", F(b"colon")),
        ("/usr/share/hash.", F(b"trailing dot")),
        ("/usr/share/CON", F(b"reserved")),
        ("/usr/share/\u{30d2}\u{30e9}\u{30ad}\u{3099}\u{30ce}.ttc", F(b"nfd")),
    ]
}

fn base_meta() -> HashMap<String, Meta> {
    let mut b = HashMap::new();
    for (k, e) in fixture() {
        let mode = match e {
            E::D => 0o755,
            E::L(_) => 0o755,
            _ => 0o644,
        };
        b.insert(k.to_string(), Meta { uid: 0, gid: 0, mode, flags: 0 });
    }
    b.insert("/private/var/db/dslocal/nodes/Default".into(), Meta { uid: 0, gid: 0, mode: 0o700, flags: 0 });
    b.insert("/usr/libexec/init_featureflags".into(), Meta { uid: 0, gid: 0, mode: 0o111, flags: 0 });
    b
}

/// The fixture as a memory tree whose contents are files under `content`.
fn mem_fixture(content: &Path) -> MemFs {
    let mut m = MemFs::new();
    let mut ino: HashMap<&str, usize> = HashMap::new();
    std::fs::create_dir_all(content).unwrap();
    for (i, (k, e)) in fixture().into_iter().enumerate() {
        let n = match e {
            E::D => Node::Dir(Default::default()),
            E::L(t) => Node::Link(t.to_string()),
            E::F(b) => {
                let p = content.join(format!("{i}"));
                std::fs::write(&p, b).unwrap();
                let id = m.add_inode(Data::Path(p), Some(1_700_000_000_000_000_000));
                ino.insert(k, id);
                Node::File(id)
            }
            E::H(first) => Node::File(ino[first]),
        };
        m.add(k, n).unwrap();
    }
    m
}

#[cfg(unix)]
fn host_fixture(root: &Path) {
    for (k, e) in fixture() {
        let p = root.join(k.trim_start_matches('/'));
        match e {
            E::D => std::fs::create_dir(&p).unwrap(),
            E::F(b) => std::fs::write(&p, b).unwrap(),
            E::H(first) => std::fs::hard_link(root.join(first.trim_start_matches('/')), &p).unwrap(),
            E::L(t) => std::os::unix::fs::symlink(t, &p).unwrap(),
        }
    }
}

fn payload(dir: &Path) {
    let w = |rel: &str, b: &[u8]| {
        let p = dir.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, b).unwrap();
    };
    w("creds/user", b"alice\n");
    w("creds/shd.b64", b"YWJj");
    w("cache/System/Library/dyld/dyld_shared_cache_x86_64", b"patched cache");
    w("cache/System/Library/dyld/dyld_shared_cache_x86_64.01", b"patched cache 1");
    w("aot/list.tsv", b"usr/bin/tool\tusr_bin_tool.x86\nusr/libexec/init_featureflags\tusr_libexec_init_featureflags.x86\n");
    w("aot/usr_bin_tool.x86", b"x86 tool");
    w("aot/usr_libexec_init_featureflags.x86", b"x86 featureflags");
    w("aot/MenuBarAgent.app/Contents/Info.plist", PLAIN_PLIST);
    w("aot/MenuBarAgent.app/Contents/MacOS/MenuBarAgent", b"menubar");
    w("Index.plist", b"bplist00 index");
}

/// Everything about a tree that ends up in an image, with hard links as groups of names.
fn snapshot(t: &Tree) -> BTreeMap<String, String> {
    let mut groups: HashMap<u64, String> = HashMap::new();
    let mut out = BTreeMap::new();
    for k in t.subtree("/") {
        let (kind, target, id) = t.entry(&k).unwrap();
        let meta = t.recorded(&k).map(|m| format!("{}:{}:{:o}:{:x}", m.uid, m.gid, m.mode, m.flags)).unwrap_or_else(|| "-".into());
        let what = match kind {
            'f' => {
                let first = groups.entry(id.unwrap()).or_insert_with(|| k.clone()).clone();
                let data = t.read_at_key(&k).unwrap();
                format!("f {} same-as {}", String::from_utf8_lossy(&data), first)
            }
            'l' => format!("l {}", target.unwrap()),
            k => format!("{k}"),
        };
        out.insert(k, format!("{what} {meta}"));
    }
    out
}

fn fixed() -> Fixed {
    Fixed { uuid: Some("01234567-89AB-4CDE-8F01-23456789ABCD".into()), now: Some(1_800_000_000.0) }
}

#[cfg(unix)]
fn diff(a: &BTreeMap<String, String>, b: &BTreeMap<String, String>) -> Vec<String> {
    let mut d = Vec::new();
    for (k, v) in a {
        match b.get(k) {
            None => d.push(format!("only host: {k} {v}")),
            Some(w) if w != v => d.push(format!("{k}: host {v} / memory {w}")),
            _ => {}
        }
    }
    for (k, v) in b {
        if !a.contains_key(k) {
            d.push(format!("only memory: {k} {v}"));
        }
    }
    d
}

#[cfg(unix)]
#[test]
fn apply_gives_the_same_tree_on_both_backends() {
    let d = tmp("apply");
    let (root, pay, content) = (d.join("root"), d.join("payload"), d.join("content"));
    std::fs::create_dir_all(&root).unwrap();
    host_fixture(&root);
    payload(&pay);
    let host = apply(Tree::new(&root, base_meta()), &pay, None, false, &fixed()).unwrap();
    let mem = apply(Tree::in_memory(mem_fixture(&content), base_meta()), &pay, None, false, &fixed()).unwrap();
    let (a, b) = (snapshot(&host), snapshot(&mem));
    let dd = diff(&a, &b);
    assert!(dd.is_empty(), "{} differences:\n{}", dd.len(), dd.join("\n"));
    assert_eq!(host.manifest(), mem.manifest());
    // the script did its work: spot checks
    assert!(a["/System/Library/LaunchDaemons/com.apple.bluetoothd.plist.off"].starts_with("f "));
    assert!(a["/System/Library/dyld/dyld_shared_cache_x86_64"].starts_with("f patched cache same-as"));
    assert!(a["/usr/libexec/init_featureflags.real"].starts_with("f x86 featureflags"));
    assert!(a["/usr/local/disabled/BTAudioHALPlugin.driver"].starts_with("d "));
    assert!(a["/usr/bin/b"].contains("same-as /usr/bin/a"));
    assert!(!a.contains_key("/System/Installation"));
    assert!(a["/System/Library/CoreServices/MenuBarAgent.app/Contents/MacOS/MenuBarAgent"].starts_with("f menubar"));
    assert!(!String::from_utf8_lossy(&mem.read("/System/Library/LaunchDaemons/com.apple.alias.plist").unwrap()).contains("_PanicOnCrash"));
    // the memory tree refers to the payload's files instead of copying them
    let m = mem.mem().unwrap();
    let Some(Node::File(i)) = m.node("/usr/bin/tool") else { panic!("no tool") };
    assert_eq!(m.inode(*i).data, Data::Path(pay.join("aot/usr_bin_tool.x86")));
    let _ = std::fs::remove_dir_all(&d);
}

#[cfg(unix)]
#[test]
fn moving_the_cache_out_of_the_payload() {
    let d = tmp("move");
    let (root, pay) = (d.join("root"), d.join("payload"));
    std::fs::create_dir_all(&root).unwrap();
    host_fixture(&root);
    payload(&pay);
    let host = apply(Tree::new(&root, base_meta()), &pay, None, true, &fixed()).unwrap();
    assert!(!pay.join("cache/System/Library/dyld/dyld_shared_cache_x86_64").exists());
    assert_eq!(host.read("/System/Library/dyld/dyld_shared_cache_x86_64").unwrap(), b"patched cache");
    let _ = std::fs::remove_dir_all(&d);
}

/// The memory tree alone, as on Windows: the same script runs, and names the host could not hold are fine.
#[test]
fn apply_in_memory_only() {
    let d = tmp("memonly");
    let (pay, content) = (d.join("payload"), d.join("content"));
    payload(&pay);
    let mem = apply(Tree::in_memory(mem_fixture(&content), base_meta()), &pay, None, true, &fixed()).unwrap();
    let s = snapshot(&mem);
    assert!(s["/usr/share/ttk::button.ntcl"].starts_with("f colon"));
    assert!(s["/usr/share/hash."].starts_with("f trailing dot"));
    assert!(s["/usr/share/CON"].starts_with("f reserved"));
    assert!(s["/var"].starts_with("l private/var"));
    assert!(s["/private/var/db/dslocal/nodes/Default/users/alice.plist"].ends_with("0:0:600:0"));
    // a memory tree never moves the payload's files
    assert!(pay.join("cache/System/Library/dyld/dyld_shared_cache_x86_64").exists());
    let _ = std::fs::remove_dir_all(&d);
}

#[cfg(unix)]
struct Rng(u64);
#[cfg(unix)]
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn pick<'a, T>(&mut self, v: &'a [T]) -> &'a T {
        &v[(self.next() % v.len() as u64) as usize]
    }
}

/// Random edits, the same on both backends: every result (Ok or Err) and the final trees must agree.
#[cfg(unix)]
#[test]
fn random_edits_agree() {
    const NAMES: [&str; 6] = ["a", "b", "c", "x.d", "ttk::y", "z."];
    let d = tmp("random");
    for seed in 1..=400u64 {
        let mut r = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15));
        let root = d.join(format!("root{seed}"));
        let content = d.join(format!("content{seed}"));
        let src = d.join("src");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(src.join("one"), b"one").unwrap();
        std::fs::create_dir_all(&root).unwrap();
        host_fixture(&root);
        let mut host = Tree::new(&root, base_meta());
        let mut mem = Tree::in_memory(mem_fixture(&content), base_meta());
        let mut paths: Vec<String> = vec!["/usr".into(), "/var".into(), "/usr/bin".into(), "/usr/bin/a".into(), "/usr/bin/upward".into()];
        for step in 0..60 {
            let mut p = r.pick(&paths).clone();
            if r.next() % 2 == 0 {
                p = join(&p, r.pick(&NAMES));
            }
            let q = r.pick(&paths).clone();
            let op = r.next() % 10;
            let data = format!("data {seed} {step}").into_bytes();
            let rel_q = format!("{}{}", "../".repeat(p.matches('/').count().saturating_sub(1)), q.trim_start_matches('/'));
            let run = |t: &mut Tree| -> String {
                let res: anyhow::Result<String> = match op {
                    0 => t.mkdir_p(&p).map(|_| String::new()),
                    1 => t.write_bytes(&p, &data, 0o644, 0, None),
                    2 => t.rewrite(&p, &data).map(|_| String::new()),
                    3 => t.mv(&p, &q),
                    4 => Ok(t.rm_file(&p).to_string()),
                    5 => Ok(t.rmdir(&p).to_string()),
                    // targets that stay in the tree: the host follows an absolute target, or `..` above the root, out
                    // of the tree into the build machine's own folders (a host artefact); the memory tree stays at
                    // the root, as macOS will
                    6 => t.symlink(&p, if step % 3 == 0 { &rel_q } else if p.matches('/').count() >= 2 { "../b" } else { "b" }).map(|_| String::new()),
                    7 => {
                        t.chmod(&p, 0o700);
                        Ok(String::new())
                    }
                    8 => t.place(&p, 0o755, 0, Some(0), Content::Copy(src.join("one"))),
                    _ => {
                        t.chown_r(&p, 501, 20);
                        Ok(String::new())
                    }
                };
                match res {
                    Ok(s) => format!("ok {s}"),
                    Err(_) => "err".to_string(),
                }
            };
            let (a, b) = (run(&mut host), run(&mut mem));
            assert_eq!(a, b, "seed {seed} step {step}: op {op} on {p} ({q})");
            let (mh, mm) = (host.manifest(), mem.manifest());
            if mh != mm {
                let mut why = Vec::new();
                for (k, _) in mh.iter().filter(|x| !mm.contains(x)).chain(mm.iter().filter(|x| !mh.contains(x))) {
                    let mut chain = String::new();
                    let mut cur = String::new();
                    for c in k.split('/').filter(|c| !c.is_empty()) {
                        cur = format!("{cur}/{c}");
                        chain += &format!(" [{cur}: host {:?} mem {:?}]", host.entry(&cur), mem.entry(&cur));
                    }
                    why.push(format!("{k}:{chain}"));
                }
                panic!("seed {seed} step {step}: op {op} on {p} ({q}) -> {a}\n{}", why.join("\n"));
            }
            if !paths.contains(&p) {
                paths.push(p);
            }
        }
        let dd = diff(&snapshot(&host), &snapshot(&mem));
        assert!(dd.is_empty(), "seed {seed}: {}", dd.join("\n"));
        assert_eq!(host.manifest(), mem.manifest(), "seed {seed}");
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&content);
    }
    let _ = std::fs::remove_dir_all(&d);
}
