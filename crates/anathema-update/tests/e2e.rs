mod common;
use anathema_update::blockdev::{Aligned, Dev};
use anathema_update::esp::{self, DiskSource};
use anathema_update::updater::{Outcome, Updater};
use common::*;
use serde_json::json;
use std::io::{Read, Seek, SeekFrom, Write};
use std::sync::atomic::Ordering;

fn updater<'a>(env: &Env, op: &'a Opener) -> Updater<'a> {
    let mut u = Updater::new(env.root(), key().verifying_key(), op);
    u.session = String::new(); // no restart to wait for here, see loader_fallback.rs
    u
}

fn stage(env: &Env, version: &str, min_from: Option<&str>) -> String {
    let files = standard_update();
    let dir = env.staged(version);
    write_update(&dir, &manifest_json(version, min_from, &files), &files);
    dir.to_str().unwrap().to_string()
}

#[test]
fn apply_confirm_rollback() {
    let env = Env::new();
    let mem = standard_image();
    let before = snapshot(&mem);
    let op = Opener::new(mem.clone());
    let u = updater(&env, &op);

    let staged = stage(&env, "0.2.0", Some("0.1.0"));
    assert_eq!(u.apply(&staged), Outcome::Done);
    let st = env.status();
    assert_eq!(st["state"], "done");
    assert_eq!(st["version"], "0.2.0");
    assert_eq!(st["message"], "Update 0.2.0 is installed. Restart to use it.");

    let after = snapshot(&mem);
    let up = standard_update();
    assert_eq!(after["efi/boot/bootx64.efi"], up[0].data);
    assert_eq!(after["anathema/xkc.bin"], up[1].data);
    assert_eq!(after["anathema/xnew.bin"], up[2].data);
    assert_eq!(after["efi/boot/bootx64.efi.prev"], before["efi/boot/bootx64.efi"]);
    assert_eq!(after["anathema/xkc.bin.prev"], before["anathema/xkc.bin"]);
    assert!(after.contains_key("anathema/xnew.bin.prev-absent"));
    assert_eq!(after["anathema/xkernel"], before["anathema/xkernel"]);
    assert_eq!(after["anathema/update-pending"], b"version=0.2.0\nprevious=0.1.0\ntries=0\nsession=\ntarget=EFI/BOOT/BOOTX64.EFI\ntarget=anathema/xkc.bin\ntarget=anathema/xnew.bin\nend\n");
    assert!(!after.keys().any(|k| k.ends_with(".new")));

    let inst = env.install();
    assert_eq!(inst["system"], "0.2.0");
    assert_eq!(inst["components"]["loader"], "0.2.0");
    assert_eq!(inst["components"]["kexts"], "0.2.0");
    assert_eq!(inst["components"]["kernel"], "27.3 (26C5056a)");
    assert_eq!(inst["previous"]["system"], "0.1.0");
    assert_eq!(inst["previous"]["components"]["loader"], "0.1.0");
    assert_eq!(inst["extra"], json!({"keep": true}));
    assert_eq!(inst["build"], "abc1234");
    assert!(inst["updated"].as_str().unwrap().ends_with('Z'));
    assert!(env.root().join("Library/Anathema/Updates/applied.json").exists());
    assert!(!env.root().join("Library/Anathema/Updates/work/0.2.0").exists());
    let log = std::fs::read_to_string(env.root().join("Library/Logs/Anathema/updater.log")).unwrap();
    assert!(log.contains("apply done"));

    // boot reached userspace
    assert_eq!(u.confirm(), Outcome::Done);
    assert_eq!(env.status()["state"], "confirmed");
    let confirmed = snapshot(&mem);
    assert!(!confirmed.contains_key("anathema/update-pending"));
    assert!(confirmed.contains_key("anathema/xkc.bin.prev"));
    // nothing pending: confirm leaves status alone
    assert_eq!(u.confirm(), Outcome::Nothing);
    assert_eq!(env.status()["state"], "confirmed");

    // undo
    assert_eq!(u.rollback(), Outcome::Done);
    assert_eq!(env.status()["state"], "rolled-back");
    assert_eq!(snapshot(&mem), before);
    let inst = env.install();
    assert_eq!(inst["system"], "0.1.0");
    assert_eq!(inst["components"]["loader"], "0.1.0");
    assert!(inst["previous"].is_null());
    assert_eq!(inst["extra"], json!({"keep": true}));

    // nothing left to undo
    assert_eq!(u.rollback(), Outcome::Failed);
    assert_eq!(env.status()["state"], "failed");
    assert!(env.status()["message"].as_str().unwrap().contains("no update to undo"));
}

/// An update that brings both kernel files and the loader, and the list of withdrawn drivers.
fn stage_kernel(env: &Env, loader: bool, withdrawn: &[&str]) -> String {
    let mut files = vec![
        UpFile { name: "xkc.bin", target: "esp:anathema/xkc.bin", component: "kexts", data: vec![12u8; 12000] },
        UpFile { name: "xkernel", target: "esp:anathema/xkernel", component: "kernel", data: vec![14u8; 3000] },
    ];
    if loader {
        files.push(UpFile { name: "BOOTX64.EFI", target: "esp:EFI/BOOT/BOOTX64.EFI", component: "loader", data: vec![11u8; 4000] });
    }
    let dir = env.staged("0.2.0");
    write_update(&dir, &manifest_json("0.2.0", None, &files), &files);
    write_revoked(&dir, &revoked_all(2, &[], &[], withdrawn));
    dir.to_str().unwrap().to_string()
}

#[test]
fn stored_drivers_keep_the_kernel() {
    let env = Env::new();
    env.store_driver("1.0.0");
    let mem = standard_image();
    let before = snapshot(&mem);
    let op = Opener::new(mem.clone());
    let u = updater(&env, &op);
    assert_eq!(u.apply(&stage_kernel(&env, true, &["0.9.0"])), Outcome::Done);

    let after = snapshot(&mem);
    for f in ["anathema/xkc.bin", "anathema/xkernel"] {
        assert_eq!(after[f], before[f], "{f}");
        assert!(!after.keys().any(|k| k.starts_with(&format!("{f}."))), "{f}");
    }
    assert_eq!(after["efi/boot/bootx64.efi"], vec![11u8; 4000]);
    assert_eq!(after["anathema/update-pending"], b"version=0.2.0\nprevious=0.1.0\ntries=0\nsession=\ntarget=EFI/BOOT/BOOTX64.EFI\nend\n");
    let applied: serde_json::Value = serde_json::from_slice(&std::fs::read(env.root().join("Library/Anathema/Updates/applied.json")).unwrap()).unwrap();
    assert_eq!(applied["targets"], json!(["EFI/BOOT/BOOTX64.EFI"]));
    assert_eq!(env.status()["message"], "Update 0.2.0 is installed. Kept your current kernel because of AnathemaHDA. Drivers need relinking. Restart to use the rest.");
    assert_eq!(env.status()["kernel_held"], true);
    assert_eq!(env.install()["kernel_held"], true);
    assert_eq!(env.status()["held_driver"], "AnathemaHDA");
    assert_eq!(env.install()["held_driver"], "AnathemaHDA");
    assert_eq!(env.install()["system"], "0.2.0");
    assert_eq!(env.install()["components"]["kernel"], "27.3 (26C5056a)");
    assert_eq!(env.install()["components"]["kexts"], "0.1.0");

    assert_eq!(u.confirm(), Outcome::Done);
    assert_eq!(env.status()["kernel_held"], true, "still after the restart");
    // a later one that says nothing about the kernel, and its undo: the kernel is as old as before
    let files = vec![UpFile { name: "xnew.bin", target: "esp:anathema/xnew.bin", component: "other", data: vec![13u8; 700] }];
    let dir = env.staged("0.3.0");
    write_update(&dir, &manifest_json("0.3.0", None, &files), &files);
    write_revoked(&dir, &revoked_all(3, &[], &[], &[]));
    assert_eq!(u.apply(dir.to_str().unwrap()), Outcome::Done);
    assert_eq!(env.install()["kernel_held"], true);
    assert_eq!(env.install()["held_driver"], "AnathemaHDA");
    assert_eq!(u.rollback(), Outcome::Done);
    assert_eq!(env.install()["kernel_held"], true);
    assert_eq!(env.install()["held_driver"], "AnathemaHDA");

    // and the undo of the one that kept it
    let env = Env::new();
    env.store_driver("1.0.0");
    let mem = standard_image();
    let op = Opener::new(mem.clone());
    let u = updater(&env, &op);
    assert_eq!(u.apply(&stage_kernel(&env, true, &[])), Outcome::Done);
    assert_eq!(u.rollback(), Outcome::Done);
    assert_eq!(snapshot(&mem), before);
    assert_eq!(env.status()["kernel_held"], false);
    assert!(env.status().get("held_driver").is_none());
    assert!(env.install().get("kernel_held").is_none() && env.install().get("held_driver").is_none());
}

#[test]
fn without_a_usable_stored_driver_the_kernel_is_replaced() {
    for case in ["none", "withdrawn", "tampered"] {
        let env = Env::new();
        if case != "none" {
            let dir = env.store_driver("1.0.0");
            if case == "tampered" {
                std::fs::write(dir.join("AnathemaHDA.kext.tar"), b"another").unwrap();
            }
        }
        let mem = standard_image();
        let op = Opener::new(mem.clone());
        let withdrawn: &[&str] = if case == "withdrawn" { &["1.0.0"] } else { &[] };
        assert_eq!(updater(&env, &op).apply(&stage_kernel(&env, true, withdrawn)), Outcome::Done, "{case}");
        let after = snapshot(&mem);
        assert_eq!((&after["anathema/xkc.bin"], &after["anathema/xkernel"]), (&vec![12u8; 12000], &vec![14u8; 3000]), "{case}");
        assert_eq!(env.status()["kernel_held"], false);
        assert!(env.status().get("held_driver").is_none() && env.install().get("held_driver").is_none(), "{case}");
        assert_eq!(env.status()["message"], "Update 0.2.0 is installed. Restart to use it.");
    }
}

#[test]
fn an_update_of_only_the_kernel_changes_nothing_while_drivers_are_stored() {
    let env = Env::new();
    env.store_driver("1.0.0");
    let mem = standard_image();
    let before = snapshot(&mem);
    let op = Opener::new(mem.clone());
    assert_eq!(updater(&env, &op).apply(&stage_kernel(&env, false, &[])), Outcome::Failed);
    assert_eq!(snapshot(&mem), before);
    assert_eq!(env.install()["system"], "0.1.0");
    assert!(env.status()["message"].as_str().unwrap().contains("only replaces the kernel"));
}

#[test]
fn undo_keeps_the_kernel_once_drivers_were_added() {
    let env = Env::new();
    let mem = standard_image();
    let before = snapshot(&mem);
    let op = Opener::new(mem.clone());
    let u = updater(&env, &op);
    assert_eq!(u.apply(&stage_kernel(&env, true, &[])), Outcome::Done);
    assert_eq!(u.confirm(), Outcome::Done);
    let updated = snapshot(&mem);
    assert_ne!(updated["anathema/xkc.bin"], before["anathema/xkc.bin"]);
    env.store_driver("1.0.0");

    assert_eq!(u.rollback(), Outcome::Done);
    let after = snapshot(&mem);
    for f in ["anathema/xkc.bin", "anathema/xkernel"] {
        assert_eq!(after[f], updated[f], "{f}");
    }
    assert_eq!(after["efi/boot/bootx64.efi"], before["efi/boot/bootx64.efi"]);
    assert_eq!(env.install()["system"], "0.1.0");
    assert_eq!(env.install()["kernel_held"], true);
    assert_eq!(env.status()["kernel_held"], true);
    assert_eq!(env.status()["held_driver"], "AnathemaHDA");
    assert_eq!(env.install()["held_driver"], "AnathemaHDA");
    assert_eq!(env.status()["message"], "Went back to version 0.1.0. Kept your current kernel because of AnathemaHDA. Drivers need relinking. Restart to use the rest.");

    // one that replaced nothing but the kernel has nothing left to undo
    let env = Env::new();
    let mem = standard_image();
    let op = Opener::new(mem.clone());
    let u = updater(&env, &op);
    assert_eq!(u.apply(&stage_kernel(&env, false, &[])), Outcome::Done);
    assert_eq!(u.confirm(), Outcome::Done);
    env.store_driver("1.0.0");
    let updated = snapshot(&mem);
    assert_eq!(u.rollback(), Outcome::Failed);
    assert_eq!(snapshot(&mem), updated);
    assert_eq!(env.install()["system"], "0.2.0");
}

#[test]
fn second_update_replaces_undo_files() {
    let env = Env::new();
    let mem = standard_image();
    let op = Opener::new(mem.clone());
    let u = updater(&env, &op);
    assert_eq!(u.apply(&stage(&env, "0.2.0", None)), Outcome::Done);
    assert_eq!(u.confirm(), Outcome::Done);
    let mid = snapshot(&mem);
    let files = vec![UpFile { name: "xkc.bin", target: "esp:anathema/xkc.bin", component: "kexts", data: vec![99u8; 4000] }];
    let dir = env.staged("0.3.0");
    write_update(&dir, &manifest_json("0.3.0", None, &files), &files);
    assert_eq!(u.apply(dir.to_str().unwrap()), Outcome::Done);
    assert_eq!(u.rollback(), Outcome::Done);
    let back = snapshot(&mem);
    assert_eq!(back["anathema/xkc.bin"], mid["anathema/xkc.bin"]);
    assert_eq!(env.install()["system"], "0.2.0");
}

#[test]
fn a_second_update_waits_for_the_restart() {
    let env = Env::new();
    let mem = standard_image();
    let op = Opener::new(mem.clone());
    let u = updater(&env, &op);
    assert_eq!(u.apply(&stage(&env, "0.2.0", None)), Outcome::Done);
    let esp = snapshot(&mem);
    let applied = env.root().join("Library/Anathema/Updates/applied.json");
    let record = std::fs::read(&applied).unwrap();
    let writes = op.writes.load(Ordering::SeqCst);
    assert_eq!(u.apply(&stage(&env, "0.3.0", None)), Outcome::Failed);
    assert_eq!(env.status()["message"], "Restart your Mac before installing another update.");
    assert_eq!(snapshot(&mem), esp, "the earlier update's pending file and undo files stay");
    assert_eq!(op.writes.load(Ordering::SeqCst), writes);
    assert_eq!(std::fs::read(&applied).unwrap(), record);
    assert_eq!(env.install()["system"], "0.2.0");
}

#[test]
fn an_undo_cut_short_can_be_run_again() {
    let mem0 = standard_image();
    let before = snapshot(&mem0);
    let mut n = 0;
    loop {
        let env = Env::new();
        let mem = mem0.deep_clone();
        let mut op = Opener::new(mem.clone());
        let u = updater(&env, &op);
        assert_eq!(u.apply(&stage(&env, "0.2.0", None)), Outcome::Done);
        assert_eq!(u.confirm(), Outcome::Done);
        op.fail_at = Some(op.writes.load(Ordering::SeqCst) + n);
        let u = updater(&env, &op);
        if u.rollback() == Outcome::Done {
            break;
        }
        op.fail_at = None;
        let u = updater(&env, &op);
        assert_eq!(u.rollback(), Outcome::Done, "after write {n} failed: {}", env.status()["message"]);
        assert_eq!(snapshot(&mem), before, "n={n}");
        assert_eq!(env.install()["system"], "0.1.0", "n={n}");
        n += 1;
    }
    assert!(n > 5, "{n}");
}

#[test]
fn a_backup_missing_before_an_undo_starts_is_still_refused() {
    let env = Env::new();
    let mem = standard_image();
    let op = Opener::new(mem.clone());
    let u = updater(&env, &op);
    assert_eq!(u.apply(&stage(&env, "0.2.0", None)), Outcome::Done);
    {
        let fs = fatfs::FileSystem::new(mem.clone(), fatfs::FsOptions::new()).unwrap();
        fs.root_dir().remove("anathema/xkc.bin.prev").unwrap();
        fs.unmount().unwrap();
    }
    let before = snapshot(&mem);
    assert_eq!(u.rollback(), Outcome::Failed);
    assert!(env.status()["message"].as_str().unwrap().contains("nothing to undo"));
    assert_eq!(snapshot(&mem), before);
}

#[test]
fn downgrade_min_from_and_trust_refused() {
    let env = Env::new();
    let mem = standard_image();
    let before = snapshot(&mem);
    let op = Opener::new(mem.clone());
    let u = updater(&env, &op);

    for (v, min) in [("0.1.0", None), ("0.0.9", None), ("0.2.0", Some("0.1.5"))] {
        let staged = stage(&env, &format!("{v}-{}", min.unwrap_or("x")), min);
        // the dir name differs from the version, only the manifest matters
        let files = standard_update();
        write_update(std::path::Path::new(&staged), &manifest_json(v, min, &files), &files);
        assert_eq!(u.apply(&staged), Outcome::Failed, "{v} {min:?}");
        assert_eq!(env.status()["state"], "failed");
        assert_eq!(snapshot(&mem), before);
    }
    assert!(env.status()["message"].as_str().unwrap().contains("needs 0.1.5"));

    // tampered manifest
    let staged = stage(&env, "0.2.0", None);
    let p = std::path::Path::new(&staged).join("manifest.json");
    let mut m = std::fs::read(&p).unwrap();
    m[20] ^= 1;
    std::fs::write(&p, m).unwrap();
    assert_eq!(u.apply(&staged), Outcome::Failed);
    assert!(env.status()["message"].as_str().unwrap().contains("not trusted"));

    // tampered file
    let staged = stage(&env, "0.2.1", None);
    std::fs::write(std::path::Path::new(&staged).join("xkc.bin"), vec![0u8; 12000]).unwrap();
    assert_eq!(u.apply(&staged), Outcome::Failed);
    assert!(env.status()["message"].as_str().unwrap().contains("does not match"));
    assert_eq!(snapshot(&mem), before);
    assert_eq!(op.writes.load(Ordering::SeqCst), 0, "nothing may be written to the ESP");

    // missing file, relative path, symlinked file
    let staged = stage(&env, "0.2.2", None);
    std::fs::remove_file(std::path::Path::new(&staged).join("xkc.bin")).unwrap();
    assert_eq!(u.apply(&staged), Outcome::Failed);
    assert_eq!(u.apply("relative/dir"), Outcome::Failed);
    let staged = stage(&env, "0.2.3", None);
    let f = std::path::Path::new(&staged).join("xkc.bin");
    std::fs::remove_file(&f).unwrap();
    #[cfg(unix)]
    {
        std::fs::write(env.dir.path().join("real.bin"), vec![12u8; 12000]).unwrap();
        std::os::unix::fs::symlink(env.dir.path().join("real.bin"), &f).unwrap();
        assert_eq!(u.apply(&staged), Outcome::Failed);
    }
    assert_eq!(op.writes.load(Ordering::SeqCst), 0);
    assert_eq!(env.install()["system"], "0.1.0");
}

#[test]
fn full_esp_refused() {
    let env = Env::new();
    let mut files = standard_files();
    files.push(("anathema/filler.bin", vec![5u8; 30 << 20]));
    let refs: Vec<(&str, &[u8])> = files.iter().map(|(p, d)| (*p, d.as_slice())).collect();
    let mem = make_image(34, &refs);
    let before = snapshot(&mem);
    let op = Opener::new(mem.clone());
    let u = updater(&env, &op);
    let big = vec![UpFile { name: "xkc.bin", target: "esp:anathema/xkc.bin", component: "kexts", data: vec![1u8; 6 << 20] }];
    let dir = env.staged("0.2.0");
    write_update(&dir, &manifest_json("0.2.0", None, &big), &big);
    assert_eq!(u.apply(dir.to_str().unwrap()), Outcome::Failed);
    assert!(env.status()["message"].as_str().unwrap().contains("not enough free space"));
    assert_eq!(snapshot(&mem), before);
}

#[test]
fn failure_injection_leaves_the_esp_untouched() {
    let files = standard_update();
    let mem0 = standard_image();
    let before = snapshot(&mem0);

    // count the writes of a clean run
    let total = {
        let env = Env::new();
        let mem = mem0.deep_clone();
        let op = Opener::new(mem);
        let dir = env.staged("0.2.0");
        write_update(&dir, &manifest_json("0.2.0", None, &files), &files);
        assert_eq!(updater(&env, &op).apply(dir.to_str().unwrap()), Outcome::Done);
        op.writes.load(Ordering::SeqCst)
    };
    assert!(total > 20, "{total}");

    let mut failed = 0;
    let mut n = 0;
    while n < total + 2 {
        let env = Env::new();
        let mem = mem0.deep_clone();
        let mut op = Opener::new(mem.clone());
        op.fail_at = Some(n);
        let dir = env.staged("0.2.0");
        write_update(&dir, &manifest_json("0.2.0", None, &files), &files);
        let out = updater(&env, &op).apply(dir.to_str().unwrap());
        if n < total {
            assert_eq!(out, Outcome::Failed, "write {n} of {total} should fail the update");
            assert_eq!(env.status()["state"], "failed", "n={n}");
            assert_eq!(snapshot(&mem), before, "ESP changed after failure at write {n}");
            assert_eq!(env.install()["system"], "0.1.0", "n={n}");
            assert!(env.install()["previous"].is_null());
            assert!(!env.root().join("Library/Anathema/Updates/applied.json").exists(), "n={n}");
            failed += 1;
        }
        n += if n < 40 { 1 } else { 5 };
    }
    assert!(failed > 10);
}

/// A wrong read-back (flaky storage) after the swap restores the old files.
#[test]
fn swap_failure_message_mentions_restore() {
    let env = Env::new();
    let files = standard_update();
    let dir = env.staged("0.2.0");
    write_update(&dir, &manifest_json("0.2.0", None, &files), &files);
    let mem = standard_image();
    let before = snapshot(&mem);
    // fail somewhere late: the last quarter of the writes of a clean run
    let total = {
        let e2 = Env::new();
        let op = Opener::new(mem.deep_clone());
        let d2 = e2.staged("0.2.0");
        write_update(&d2, &manifest_json("0.2.0", None, &files), &files);
        updater(&e2, &op).apply(d2.to_str().unwrap());
        op.writes.load(Ordering::SeqCst)
    };
    let mut op = Opener::new(mem.clone());
    op.fail_at = Some(total - 3);
    assert_eq!(updater(&env, &op).apply(dir.to_str().unwrap()), Outcome::Failed);
    assert!(env.status()["message"].as_str().unwrap().contains("previous version was restored"));
    assert_eq!(snapshot(&mem), before);
}

#[test]
fn queue_processing() {
    let env = Env::new();
    let mem = standard_image();
    let op = Opener::new(mem.clone());
    let u = updater(&env, &op);
    let spool = env.root().join("Library/Anathema/Updates/requests");
    std::fs::create_dir_all(&spool).unwrap();

    // nothing queued and nothing pending
    assert_eq!(u.process_queue(), vec![Outcome::Nothing]);

    let staged = stage(&env, "0.2.0", None);
    std::fs::write(spool.join("a.json"), serde_json::to_vec(&json!({"action":"apply","staged":staged})).unwrap()).unwrap();
    // junk the helper must ignore and delete
    std::fs::write(spool.join("big.json"), vec![b' '; 70 * 1024]).unwrap();
    std::fs::create_dir(spool.join("dir")).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink("/etc/passwd", spool.join("link.json")).unwrap();
    assert_eq!(u.process_queue(), vec![Outcome::Done]);
    assert_eq!(std::fs::read_dir(&spool).unwrap().count(), 0); // the directory is thrown away too
    assert_eq!(env.install()["system"], "0.2.0");

    // garbage and unknown actions fail without touching anything
    std::fs::write(spool.join("b.json"), b"{not json").unwrap();
    std::fs::write(spool.join("c.json"), br#"{"action":"format","staged":"/"}"#).unwrap();
    assert_eq!(u.process_queue(), vec![Outcome::Failed, Outcome::Failed]);
    assert_eq!(env.install()["system"], "0.2.0");

    std::fs::write(spool.join("d.json"), br#"{"action":"rollback"}"#).unwrap();
    assert_eq!(u.process_queue(), vec![Outcome::Done]);
    assert_eq!(env.install()["system"], "0.1.0");
}

// ------------------------------------------------------------------ aligned adapter

#[test]
fn aligned_adapter_on_a_file() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("esp.img");
    let f = std::fs::OpenOptions::new().read(true).write(true).create(true).truncate(true).open(&path).unwrap();
    f.set_len(34 << 20).unwrap();
    {
        let mut a = Aligned::new(f, None).unwrap();
        fatfs::format_volume(&mut a, fatfs::FormatVolumeOptions::new().fat_type(fatfs::FatType::Fat32).bytes_per_cluster(512)).unwrap();
        a.flush().unwrap();
        let fs = fatfs::FileSystem::new(a, fatfs::FsOptions::new()).unwrap();
        fs.root_dir().create_dir("anathema").unwrap();
        let data: Vec<u8> = (0..100_000u32).map(|i| (i * 7) as u8).collect();
        fs.root_dir().create_file("anathema/odd.bin").unwrap().write_all(&data).unwrap();
        fs.unmount().unwrap();
    }
    // a plain, unaligned reader sees the same file system
    let f = std::fs::File::open(&path).unwrap();
    let fs = fatfs::FileSystem::new(f, fatfs::FsOptions::new()).unwrap();
    let mut got = Vec::new();
    fs.root_dir().open_file("anathema/odd.bin").unwrap().read_to_end(&mut got).unwrap();
    let want: Vec<u8> = (0..100_000u32).map(|i| (i * 7) as u8).collect();
    assert_eq!(got, want);

    // odd offsets and lengths round-trip, reads past the end stop
    let mem = Mem::new(vec![0u8; 4096]);
    let s = Strict { inner: mem.clone(), writes: Default::default(), fail_at: None, fail_from: None };
    let mut a = Aligned::new(s, Some(4096)).unwrap();
    a.seek(SeekFrom::Start(509)).unwrap();
    a.write_all(&[1, 2, 3, 4, 5, 6, 7]).unwrap();
    a.seek(SeekFrom::Start(500)).unwrap();
    let mut b = [0u8; 20];
    a.read_exact(&mut b).unwrap();
    assert_eq!(&b[9..16], &[1, 2, 3, 4, 5, 6, 7]);
    a.flush().unwrap();
    assert_eq!(&mem.data.lock().unwrap()[509..516], &[1, 2, 3, 4, 5, 6, 7]);
    a.seek(SeekFrom::Start(4090)).unwrap();
    let mut b = [0u8; 20];
    assert_eq!(a.read(&mut b).unwrap(), 6);
    assert!(a.write_all(&[0u8; 20]).is_err());
}

// ------------------------------------------------------------------ discovery

struct Slice {
    disk: Mem,
    off: u64,
    len: u64,
    pos: u64,
}
impl Read for Slice {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = buf.len().min(self.len.saturating_sub(self.pos) as usize);
        let mut d = self.disk.clone();
        d.seek(SeekFrom::Start(self.off + self.pos))?;
        let k = d.read(&mut buf[..n])?;
        self.pos += k as u64;
        Ok(k)
    }
}
impl Write for Slice {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let mut d = self.disk.clone();
        d.seek(SeekFrom::Start(self.off + self.pos))?;
        let k = d.write(buf)?;
        self.pos += k as u64;
        Ok(k)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
impl Seek for Slice {
    fn seek(&mut self, to: SeekFrom) -> std::io::Result<u64> {
        self.pos = match to {
            SeekFrom::Start(p) => p,
            SeekFrom::Current(d) => self.pos.checked_add_signed(d).unwrap(),
            SeekFrom::End(d) => self.len.checked_add_signed(d).unwrap(),
        };
        Ok(self.pos)
    }
}

/// GPT disk: partition 1 is a plain data partition, 2 and 3 are ESPs holding `a` and `b`.
fn gpt_disk(parts: &[(Option<[u8; 16]>, &Mem)]) -> Mem {
    let start = 2048u64 * 512;
    let total: u64 = start + parts.iter().map(|(_, m)| m.len()).sum::<u64>() + (1 << 20);
    let mut d = vec![0u8; total as usize];
    d[512..520].copy_from_slice(b"EFI PART");
    d[512 + 72..512 + 80].copy_from_slice(&2u64.to_le_bytes());
    d[512 + 80..512 + 84].copy_from_slice(&128u32.to_le_bytes());
    d[512 + 84..512 + 88].copy_from_slice(&128u32.to_le_bytes());
    let mut at = start;
    for (i, (guid, m)) in parts.iter().enumerate() {
        let e = 1024 + i * 128;
        let g = guid.unwrap_or([0xAF; 16]);
        d[e..e + 16].copy_from_slice(&g);
        d[e + 32..e + 40].copy_from_slice(&(at / 512).to_le_bytes());
        d[e + 40..e + 48].copy_from_slice(&((at + m.len()) / 512 - 1).to_le_bytes());
        d[at as usize..(at + m.len()) as usize].copy_from_slice(&m.data.lock().unwrap());
        at += m.len();
    }
    Mem::new(d)
}

const ESP_GUID: [u8; 16] = [0x28, 0x73, 0x2A, 0xC1, 0x1F, 0xF8, 0xD2, 0x11, 0xBA, 0x4B, 0x00, 0xA0, 0xC9, 0x3E, 0xC9, 0x3B];

struct Fake {
    disks: Vec<(String, Mem)>,
}

impl Fake {
    fn find(&self, path: &str) -> (Mem, Option<usize>) {
        // "<disk>" or "<disk>s<n>"
        for (name, m) in &self.disks {
            if path == name {
                return (m.clone(), None);
            }
            if let Some(n) = path.strip_prefix(&format!("{name}s")) {
                return (m.clone(), Some(n.parse().unwrap()));
            }
        }
        panic!("no such device {path}");
    }
}

impl DiskSource for Fake {
    fn whole_disks(&self) -> Vec<String> {
        self.disks.iter().map(|d| d.0.clone()).collect()
    }
    fn partition_path(&self, disk: &str, n: usize) -> String {
        format!("{disk}s{n}")
    }
    fn open(&self, path: &str, _write: bool, len: Option<u64>) -> std::io::Result<Box<dyn Dev>> {
        let (disk, part) = self.find(path);
        match part {
            None => Ok(Box::new(Aligned::new(disk.clone(), Some(disk.len()))?)),
            Some(n) => {
                // walk the table the same way the code under test does
                let d = disk.data.lock().unwrap();
                let e = 1024 + (n - 1) * 128;
                let first = u64::from_le_bytes(d[e + 32..e + 40].try_into().unwrap());
                let last = u64::from_le_bytes(d[e + 40..e + 48].try_into().unwrap());
                drop(d);
                assert_eq!(len, Some((last - first + 1) * 512));
                Ok(Box::new(Aligned::new(Slice { disk, off: first * 512, len: len.unwrap(), pos: 0 }, len)?))
            }
        }
    }
}

fn image_with_uuid(uuid: &str) -> Mem {
    let args = format!("-v boot-uuid={uuid}\n");
    make_image(34, &[("anathema/xargs.txt", args.as_bytes())])
}

#[test]
fn discovery_picks_the_matching_esp() {
    let a = image_with_uuid("AAAAAAAA-0000-0000-0000-000000000001");
    let b = image_with_uuid(UUID);
    let c = make_image(34, &[("anathema/other.txt", b"x")]); // an ESP of something else
    let data = make_image(34, &[]);
    let disk = gpt_disk(&[(None, &data), (Some(ESP_GUID), &a), (Some(ESP_GUID), &c), (Some(ESP_GUID), &b)]);
    let other_disk = gpt_disk(&[(Some(ESP_GUID), &c)]);
    let src = Fake { disks: vec![("d0".into(), other_disk), ("d1".into(), disk)] };

    let (path, len) = esp::discover(&src, UUID).unwrap();
    assert_eq!(path, "d1s4");
    assert_eq!(len, 34 << 20);
    // case-insensitive
    assert_eq!(esp::discover(&src, &UUID.to_ascii_uppercase()).unwrap().0, "d1s4");
    assert_eq!(esp::discover(&src, "AAAAAAAA-0000-0000-0000-000000000001").unwrap().0, "d1s2");
    assert!(esp::discover(&src, "no-such-uuid").unwrap_err().contains("Could not find"));

    // the opener hands out a usable device
    let op = esp::Discovering::new(src, UUID.to_string());
    use anathema_update::esp::EspOpener;
    let dev = op.open().unwrap();
    let fs = fatfs::FileSystem::new(dev, fatfs::FsOptions::new()).unwrap();
    assert!(fs.root_dir().open_file("anathema/xargs.txt").is_ok());
}

#[test]
fn discovery_refuses_two_matches() {
    let a = image_with_uuid(UUID);
    let b = image_with_uuid(UUID);
    let disk = gpt_disk(&[(Some(ESP_GUID), &a), (Some(ESP_GUID), &b)]);
    let src = Fake { disks: vec![("d0".into(), disk)] };
    assert!(esp::discover(&src, UUID).unwrap_err().contains("More than one"));
}

#[test]
fn boot_uuid_parsing() {
    assert_eq!(esp::boot_uuid_of("-v boot-uuid=ABC-1 x=2").as_deref(), Some("abc-1"));
    assert_eq!(esp::boot_uuid_of("-v x=2"), None);
}
