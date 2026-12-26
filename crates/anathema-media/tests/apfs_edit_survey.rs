//! What the editor would refuse on a volume macOS has used: every entry is replaced (files) and renamed in memory on
//! a read-only image, and the refusals are counted by top directory and reason. Nothing is ever written.
//! `APFS_OBS_IMAGE=IMAGE[@BYTES|@pN] APFS_OBS_VOLUME=NAME cargo test --release ... -- --ignored --nocapture`
#![cfg(unix)]

use anathema_media::apfs_edit::fs::Attrs;
use anathema_media::apfs_edit::Editor;
use std::collections::BTreeMap;

#[test]
#[ignore = "needs a used volume (APFS_OBS_IMAGE, APFS_OBS_VOLUME)"]
fn survey_of_a_used_volume() {
    let (Ok(img), Ok(vol)) = (std::env::var("APFS_OBS_IMAGE"), std::env::var("APFS_OBS_VOLUME")) else { return };
    let mut ed = Editor::open(&img, false).unwrap();
    eprintln!("container: {:?}, {} free blocks", ed.container_refusal(), ed.free_blocks());
    for v in &ed.vols {
        eprintln!("volume {:?}: {}", v.name, v.refusal.as_deref().unwrap_or("editable"));
    }
    ed.select_read(&vol).unwrap();
    let mut count: BTreeMap<(String, String), u64> = BTreeMap::new();
    let mut note = |top: &str, what: String| *count.entry((what, top.to_string())).or_default() += 1;
    // breadth first, so that walking it backwards meets children before their directory
    let mut all = vec![(String::new(), 2u64, 4u16)];
    let mut i = 0;
    while i < all.len() {
        let (path, id, kind) = all[i].clone();
        i += 1;
        if kind != 4 {
            continue;
        }
        for e in ed.entries(id).unwrap() {
            all.push((format!("{path}/{}", e.name), e.id, e.kind));
        }
    }
    let top = |p: &str| {
        let mut c = p.split('/').skip(1);
        match c.next() {
            Some("private") => format!("/private/{}", c.next().unwrap_or("")),
            Some(x) => format!("/{x}"),
            None => "/".into(),
        }
    };
    for (path, id, kind) in all.iter().skip(1) {
        let t = top(path);
        note(&t, format!("is: kind {kind}"));
        let ino = match ed.inode(*id) {
            Ok(i) => i,
            Err(e) => {
                note(&t, format!("is: unreadable inode: {e}"));
                continue;
            }
        };
        if ino.bsd() != 0 {
            note(&t, format!("is: file flags {:#x}", ino.bsd()));
        }
        if ino.flags() & 0x410 != 0 {
            note(&t, "is: cloned or once cloned".into());
        }
        if ino.flags() & 6 != 0 {
            note(&t, "is: keeps directory statistics".into());
        }
        if *kind != 4 && ino.nlink() > 1 {
            note(&t, "is: has hard links".into());
        }
        for (k, v) in ed.records(*id).unwrap() {
            if k[7] >> 4 == 4 && v[0] & 1 != 0 {
                let name = String::from_utf8_lossy(&k[10..k.len() - 1]).into_owned();
                note(&t, format!("is: large (stream) xattr {name}"));
            }
        }
    }
    let total = all.len();
    let mut seen = std::collections::BTreeSet::new();
    for (n, (path, _, kind)) in all.iter().enumerate().skip(1).rev() {
        let t = top(path);
        // the last part of an error, without the names in it, is the reason
        let mut reason = |e: anyhow::Error| {
            let s = format!("{:#}", e);
            let s = s.rsplit(": ").next().unwrap_or("").to_string();
            let masked = s.split(|c: char| c.is_ascii_digit()).collect::<Vec<_>>().join("#");
            if seen.insert((masked.clone(), t.clone())) {
                eprintln!("example in {t}: {s}");
            }
            masked
        };
        if *kind == 8 {
            if let Err(e) = ed.put_from(path, 0, &mut std::io::empty(), Attrs::default()) {
                note(&t, format!("refused replace: {}", reason(e)));
            }
        }
        if let Err(e) = ed.rename(path, &format!("{path}.moved{n}")) {
            note(&t, format!("refused move: {}", reason(e)));
        }
    }
    eprintln!("{total} entries");
    let mut sum: BTreeMap<&str, u64> = BTreeMap::new();
    for ((what, _), n) in &count {
        *sum.entry(what).or_default() += n;
    }
    for (what, n) in &sum {
        let mut by: Vec<_> = count.iter().filter(|((w, _), _)| w == what).map(|((_, t), n)| (*n, t.clone())).collect();
        by.sort_by(|a, b| b.0.cmp(&a.0));
        by.truncate(6);
        eprintln!("{n:>8}  {what}   {}", by.iter().map(|(n, t)| format!("{t} {n}")).collect::<Vec<_>>().join(", "));
    }
}

/// An update-shaped transaction on a COPY of a used volume, which is changed: thousands of system files moved aside
/// and written again, others replaced in place (compressed and hard-linked ones among them), some removed. Check the
/// result with `fsck_apfs`. `APFS_UPDATE_IMAGE=COPY APFS_OBS_VOLUME=NAME`.
#[test]
#[ignore = "changes a copy of a used volume (APFS_UPDATE_IMAGE, APFS_OBS_VOLUME)"]
fn update_a_copy_of_a_used_volume() {
    let (Ok(img), Ok(vol)) = (std::env::var("APFS_UPDATE_IMAGE"), std::env::var("APFS_OBS_VOLUME")) else { return };
    let mut ed = Editor::open(&img, false).unwrap();
    ed.select_read(&vol).unwrap();
    // every file under these, except clones
    let mut files = vec![];
    let mut stack: Vec<String> = ["/usr", "/System/Library/CoreServices", "/System/Applications", "/Library/Apple"].map(String::from).to_vec();
    while let Some(dir) = stack.pop() {
        for (name, id, kind) in ed.ls(&dir).unwrap() {
            let p = format!("{dir}/{name}");
            match kind {
                'd' => stack.push(p),
                '-' => {
                    let ino = ed.inode(id).unwrap();
                    if ino.flags() & 0x410 == 0 {
                        files.push((p, id, ino.bsd() & 0x20 != 0, ino.nlink() > 1));
                    }
                }
                _ => {}
            }
        }
    }
    let moved: Vec<_> = files.iter().step_by(7).take(2500).collect();
    let replaced: Vec<_> = files.iter().skip(3).step_by(7).take(2500).collect();
    let removed: Vec<_> = files.iter().skip(5).step_by(7).filter(|f| !f.3).take(500).collect();
    let count = |v: &[&(String, u64, bool, bool)]| (v.len(), v.iter().filter(|f| f.2).count(), v.iter().filter(|f| f.3).count());
    eprintln!("(files, compressed, hard linked): moved {:?}, replaced {:?}, removed {:?}", count(&moved), count(&replaced), count(&removed));
    let data = |i: usize| vec![(i % 251) as u8 + 1; 1 + (i * 7919) % 200_000];
    let (r, mut ed) = anathema_media::apfs_edit::transaction(&img, &vol, false, Default::default(), &mut |ed| {
        for d in ["/private/var/db/anathema", "/private/var/db/anathema/previous"] {
            if ed.ls(d).is_err() {
                ed.mkdir(d, Attrs::default())?;
            }
        }
        for (i, f) in moved.iter().enumerate() {
            ed.rename(&f.0, &format!("/private/var/db/anathema/previous/{i}"))?;
            ed.put_file(&f.0, &data(i), Attrs { mode: Some(0o755), ..Default::default() })?;
        }
        for (i, f) in replaced.iter().enumerate() {
            ed.put_file(&f.0, &data(i), Attrs::default())?;
        }
        for f in &removed {
            ed.rm(&f.0)?;
        }
        ed.symlink("/private/var/db/anathema/current", "previous", Attrs::default())?;
        ed.rename("/usr/share", "/private/var/db/anathema/previous/share")
    })
    .unwrap();
    eprintln!("{r:?}");
    ed.verify_spaceman().ok();
    let mut ed = Editor::open(&img, false).unwrap();
    assert!(ed.container_refusal().is_none());
    ed.verify_spaceman().unwrap();
    ed.select_read(&vol).unwrap();
    let (have, sum) = ed.alloc_balance().unwrap();
    assert_eq!(have, sum, "apfs_fs_alloc_count");
}
