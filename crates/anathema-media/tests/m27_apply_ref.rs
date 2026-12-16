//! Compares a tree made by `m27-untar` + `m27-apply` with the reference image (read only, via `qemu-nbd -r`).
//! Skipped unless the environment names the inputs:
//!   M27_REF   = nbd:/tmp/m27ref.sock@209735680   (qemu-nbd -r -t -k SOCK pipe273.target.qcow2; offset of the APFS partition)
//!   M27_TREE  = the applied tree, M27_META = its meta.json (the reference is an autologin build: apply with `--autologin`)
//! See docs/apfs-writer.md, "Host-side apply", for how the inputs are made and which differences are expected.
#![cfg(unix)] // needs apfsck/qemu-nbd and unix sockets/modes
use anathema_media::apfs::{Container, Volume};
use anathema_media::nbd::NbdAt;
use anathema_media::plist_io::{normalize, parse_any};
use std::path::PathBuf;

fn env(k: &str) -> Option<String> {
    std::env::var(k).ok()
}

fn read_ref(v: &Volume, p: &str) -> Option<Vec<u8>> {
    let i = v.lookup(p, true).ok()?;
    v.read_file(&i).ok()
}

#[test]
fn applied_tree_matches_reference() {
    let (Some(r), Some(tree), Some(meta)) = (env("M27_REF"), env("M27_TREE"), env("M27_META")) else {
        return eprintln!("skip: M27_REF / M27_TREE / M27_META not set");
    };
    let tree = PathBuf::from(tree);
    let meta: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(meta).unwrap()).unwrap();
    let c = Container::open(Box::new(NbdAt::open(r.strip_prefix("nbd:").unwrap()).unwrap())).unwrap();
    let v = c.open_volume(0).unwrap();
    let mut bad: Vec<String> = vec![];
    let mut ok = 0;

    // plists: semantic equality (order-independent)
    let plists = [
        "private/var/db/dslocal/nodes/Default/users/anathema.plist",
        "private/var/db/dslocal/nodes/Default/groups/admin.plist",
        "Library/Preferences/com.apple.loginwindow.plist",
        "Library/Preferences/com.apple.SoftwareUpdate.plist",
        "Library/Preferences/com.apple.commerce.plist",
        "Users/anathema/Library/Preferences/com.apple.loginwindow.plist",
        "private/var/db/com.apple.xpc.launchd/disabled.plist",
        "System/Library/LaunchDaemons/com.apple.WindowServer.plist",
        "System/Library/LaunchDaemons/com.apple.kernelmanagerd.plist",
        "System/Library/LaunchDaemons/com.apple.kernelmanager_helper.plist",
        "System/Library/LaunchDaemons/com.apple.logd.plist",
        "System/Library/LaunchDaemons/com.apple.mobile.usermanagerd.plist",
        "System/Library/LaunchDaemons/com.apple.remoted.plist",
        "System/Library/LaunchDaemons/com.apple.watchdogd.plist.off",
    ];
    for p in plists {
        let (Some(a), Ok(b)) = (read_ref(&v, &format!("/{p}")), std::fs::read(tree.join(p))) else {
            bad.push(format!("{p}: missing on one side"));
            continue;
        };
        let (a, b) = (parse_any(&a).unwrap().0, parse_any(&b).unwrap().0);
        if normalize(&a) == normalize(&b) {
            ok += 1;
        } else {
            bad.push(format!("{p}: plist differs"));
        }
    }
    // exact bytes
    for p in ["private/etc/kcpassword", "usr/libexec/init_featureflags", "Users/anathema/Library/Application Support/com.apple.wallpaper/Store/Index.plist"] {
        if read_ref(&v, &format!("/{p}")) == std::fs::read(tree.join(p)).ok() {
            ok += 1;
        } else {
            bad.push(format!("{p}: bytes differ"));
        }
    }
    // dslocal: every record of the tree exists in the reference with equal content (the reference also has the
    // helper's 2 config records, which come from the donor dslocal and are not in the tree)
    let ds = "private/var/db/dslocal/nodes/Default";
    let mut n_ds = 0;
    for d in std::fs::read_dir(tree.join(ds)).unwrap() {
        let d = d.unwrap();
        for f in std::fs::read_dir(d.path()).unwrap() {
            let f = f.unwrap();
            let rel = format!("{ds}/{}/{}", d.file_name().to_string_lossy(), f.file_name().to_string_lossy());
            n_ds += 1;
            match read_ref(&v, &format!("/{rel}")) {
                Some(a) if normalize(&parse_any(&a).unwrap().0) == normalize(&parse_any(&std::fs::read(f.path()).unwrap()).unwrap().0) => ok += 1,
                Some(_) => bad.push(format!("{rel}: differs")),
                None => bad.push(format!("{rel}: not in the reference")),
            }
        }
    }
    // owner and mode: for every meta entry and every compared path the reference inode agrees (default owner 0:0)
    let mut paths: Vec<String> = meta.as_object().unwrap().keys().cloned().collect();
    paths.extend(plists.iter().map(|s| s.to_string()));
    let mut n_own = 0;
    for p in paths {
        let Ok(i) = v.lookup(&format!("/{p}"), false) else { continue };
        let m = meta.get(&p);
        let uid = m.and_then(|m| m["uid"].as_u64()).unwrap_or(0) as u32;
        let gid = m.and_then(|m| m["gid"].as_u64()).unwrap_or(0) as u32;
        let mode = m.and_then(|m| m["mode"].as_u64()).map(|x| x as u16).unwrap_or_else(|| host_mode(&tree.join(&p)));
        n_own += 1;
        if i.is_symlink() {
            continue;
        }
        if (i.uid, i.gid, i.mode & 0o7777) != (uid, gid, mode & 0o7777) {
            bad.push(format!("{p}: reference {}:{} {:o}, ours {uid}:{gid} {:o}", i.uid, i.gid, i.mode & 0o7777, mode & 0o7777));
        } else {
            ok += 1;
        }
    }
    eprintln!("{ok} comparisons equal ({n_ds} dslocal records, {n_own} owner/mode checks), {} differences:", bad.len());
    for b in &bad {
        eprintln!("  DIFF {b}");
    }
    // known, explained differences (see the plan): none of the above may differ except these
    let unexpected: Vec<_> = bad.iter().filter(|b| !b.starts_with("Library/Preferences/com.apple.CoreDisplay")).collect();
    assert!(unexpected.is_empty(), "{unexpected:#?}");
}

#[cfg(unix)]
fn host_mode(p: &std::path::Path) -> u16 {
    use std::os::unix::fs::PermissionsExt;
    std::fs::symlink_metadata(p).map(|m| (m.permissions().mode() & 0o7777) as u16).unwrap_or(0)
}
#[cfg(not(unix))]
fn host_mode(_: &std::path::Path) -> u16 {
    0
}
