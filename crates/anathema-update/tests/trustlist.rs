//! A system update replaces anathema/xkc.bin with one built for everybody, whose AnathemaAMFI has an empty trust cache
//! slot: the installed list of this Mac's system programs must come along, or the update must not go in.
mod common;
use anathema_update::updater::{Outcome, Updater};
use common::*;
use sha2::{Digest, Sha256};

fn list(n: u8) -> Vec<u8> {
    let mut b = vec![0u8; 32];
    b[..4].copy_from_slice(b"ANTC");
    b[4] = 1;
    b[24] = n;
    for i in 0..n {
        b.extend_from_slice(&[i + 1; 20]);
        b.extend_from_slice(&[2, 1]);
    }
    let h = Sha256::digest(&b);
    b.extend_from_slice(&h);
    b
}

/// a kext collection with AnathemaAMFI's slot (tools/m27/kext/AnathemaAMFI/build.sh) holding `list`
fn collection(fill: u8, list: Option<&[u8]>) -> Vec<u8> {
    let mut i = vec![fill; 3000];
    if let Some(l) = list {
        i.extend_from_slice(b"AnathemaTCSlot1\0");
        i.extend_from_slice(&1024u32.to_le_bytes());
        i.extend_from_slice(&(l.len() as u32).to_le_bytes());
        let mut r = vec![0u8; 1024];
        r[..l.len()].copy_from_slice(l);
        i.extend(r);
    }
    i.extend(vec![fill; 2000]);
    i
}

fn run(installed: &[u8], update: &[u8]) -> (Outcome, std::collections::BTreeMap<String, Vec<u8>>, Env) {
    let env = Env::new();
    let mut files = standard_files();
    files[1].1 = installed.to_vec();
    let refs: Vec<(&str, &[u8])> = files.iter().map(|(p, d)| (*p, d.as_slice())).collect();
    let mem = make_image(36, &refs);
    let op = Opener::new(mem.clone());
    let mut u = Updater::new(env.root(), key().verifying_key(), &op);
    u.session = String::new();
    let up = vec![UpFile { name: "xkc.bin", target: "esp:anathema/xkc.bin", component: "kexts", data: update.to_vec() }];
    let dir = env.staged("0.2.0");
    write_update(&dir, &manifest_json("0.2.0", None, &up), &up);
    let r = u.apply(dir.to_str().unwrap());
    (r, snapshot(&mem), env)
}

#[test]
fn the_installed_list_is_carried_into_the_new_collection() {
    let l = list(3);
    let (old, new) = (collection(2, Some(&l)), collection(9, Some(&[])));
    let (r, after, env) = run(&old, &new);
    assert_eq!(r, Outcome::Done, "{}", env.status());
    assert_eq!(after["anathema/xkc.bin"], collection(9, Some(&l)), "the update's collection with this Mac's list");
    assert_eq!(after["anathema/xkc.bin.prev"], old);
    let log = std::fs::read_to_string(env.root().join("Library/Logs/Anathema/updater.log")).unwrap();
    assert!(log.contains(&format!("trust cache: {} bytes carried", l.len())));
}

#[test]
fn an_install_without_a_list_takes_only_a_collection_that_reads_none() {
    let new = collection(9, None);
    let (r, after, _) = run(&collection(2, None), &new);
    assert_eq!(r, Outcome::Done);
    assert_eq!(after["anathema/xkc.bin"], new);
    // the loader would not start this one: its place for the list would stay empty
    let old = collection(2, None);
    let (r, after, env) = run(&old, &collection(9, Some(&[])));
    assert_eq!(r, Outcome::Failed);
    assert!(env.status()["message"].as_str().unwrap().contains("list of system programs"));
    assert_eq!(after["anathema/xkc.bin"], old, "nothing changed");
}

#[test]
fn a_collection_with_no_room_for_the_list_is_refused() {
    let old = collection(2, Some(&list(3)));
    let (r, after, env) = run(&old, &collection(9, None));
    assert_eq!(r, Outcome::Failed);
    assert!(env.status()["message"].as_str().unwrap().contains("list of system programs"));
    assert_eq!(after["anathema/xkc.bin"], old, "nothing changed");
    assert!(!after.contains_key("anathema/xkc.bin.prev"));
}
