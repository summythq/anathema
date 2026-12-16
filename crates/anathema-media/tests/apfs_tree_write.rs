// Round trip: build an image with apfs_tree_write, read it back with the crate's own reader.
use anathema_media::apfs::{open_image, Container};
use anathema_media::apfs_tree::parse_manifest;
use anathema_media::apfs_tree_write::{self, Data, Ent, Ino, Kind, Opts, Tree};
use anathema_media::apfs_write::ROLE_PREBOOT;
use anathema_media::readat::FileAt;

fn tmp(name: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("apfs-write-test-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    d.join(name)
}

fn file(uid: u32, perm: u16, data: Vec<u8>) -> Ino {
    let mut i = Ino::new(Kind::File);
    i.uid = uid;
    i.gid = 20;
    i.perm = perm;
    i.size = data.len() as u64;
    i.data = Data::Bytes(data);
    i.mtime = 1_700_000_000_000_000_000;
    i
}

fn sample() -> Tree {
    let mut t = Tree::default();
    t.inodes.push(Ino::new(Kind::Dir)); // 0 root
    let mut sys = Ino::new(Kind::Dir);
    sys.flags = 0x80000;
    t.inodes.push(sys); // 1 System
    t.ents.push(Ent { parent: 0, name: "System".into(), ino: 1 });
    // enough entries for a multi-level fs tree
    for i in 0..1500u32 {
        let mut f = file(i % 3, 0o644, format!("file {i}\n").into_bytes());
        if i % 100 == 0 {
            f.xattrs.push(("com.apple.big".into(), vec![i as u8; 9000]));
            f.xattrs.push(("com.apple.small".into(), b"tiny".to_vec()));
        }
        t.inodes.push(f);
        let ino = t.inodes.len() - 1;
        t.ents.push(Ent { parent: 1, name: format!("f{i:04}"), ino });
    }
    let mut sparse = vec![0u8; 5 << 20];
    sparse[0] = 1;
    sparse[(5 << 20) - 1] = 2;
    t.inodes.push(file(0, 0o4755, sparse));
    let sp = t.inodes.len() - 1;
    t.ents.push(Ent { parent: 0, name: "sparse".into(), ino: sp });
    t.ents.push(Ent { parent: 1, name: "sparse-link".into(), ino: sp }); // hard link
    t.inodes.push(Ino::new(Kind::Symlink("System/f0001".into())));
    let sl = t.inodes.len() - 1;
    t.ents.push(Ent { parent: 0, name: "link".into(), ino: sl });
    t.inodes.push(file(501, 0o600, b"caf\xc3\xa9".to_vec()));
    let uni = t.inodes.len() - 1;
    t.ents.push(Ent { parent: 0, name: "Caf\u{e9}.txt".into(), ino: uni });
    t
}

#[test]
fn write_then_read_back() {
    let tree = sample();
    let uuid = apfs_tree_write::parse_uuid("117AD55B-698C-4DC9-BD99-2B66D567A99E").unwrap();
    for gpt in [false, true] {
        let img = tmp(if gpt { "gpt.img" } else { "raw.img" });
        let o = Opts { size: Some(64 << 20), vol_uuid: uuid, nx_uuid: [7; 16], volname: "M27".into(), case_sensitive: false, role: 0, preboot: None, gpt, time: None };
        apfs_tree_write::write(&tree, &img, &o).unwrap();
        let c = if gpt { open_image(&img).unwrap() } else { Container::open(Box::new(FileAt::open(&img).unwrap())).unwrap() };
        let vols = c.volumes().unwrap();
        assert_eq!(vols.len(), 1);
        assert_eq!(vols[0].name, "M27");
        // volume uuid at offset 240 of the superblock is what boot-uuid matches
        let raw = std::fs::read(&img).unwrap();
        let base = if gpt { 1 << 20 } else { 0 };
        assert!(raw[base + 32..base + 36] == *b"NXSB");
        assert!(raw.windows(16).any(|w| w == uuid));
        let v = c.open_volume(0).unwrap();
        let root = v.lookup("/", true).unwrap();
        assert_eq!(v.list_dir(root.id).unwrap().len(), 4);
        let sys = v.lookup("/System", true).unwrap();
        assert_eq!(sys.bsd_flags, 0x80000);
        assert_eq!(v.list_dir(sys.id).unwrap().len(), 1501);
        for i in [0u32, 1, 777, 1499] {
            let f = v.lookup(&format!("/System/f{i:04}"), true).unwrap();
            assert_eq!(v.read_file(&f).unwrap(), format!("file {i}\n").into_bytes());
            assert_eq!((f.uid, f.gid, f.mode), (i % 3, 20, 0o100644));
            assert_eq!(f.mtime, 1_700_000_000_000_000_000);
        }
        let big = v.lookup("/System/f0100", true).unwrap();
        assert_eq!(v.xattr(big.id, "com.apple.big").unwrap().unwrap(), vec![100u8; 9000]);
        assert_eq!(v.xattr(big.id, "com.apple.small").unwrap().unwrap(), b"tiny");
        let sp = v.lookup("/sparse", true).unwrap();
        let spl = v.lookup("/System/sparse-link", true).unwrap();
        assert_eq!(sp.id, spl.id);
        assert_eq!(sp.nlink, 2);
        assert_eq!(sp.mode, 0o104755);
        let d = v.read_file(&sp).unwrap();
        assert_eq!((d.len(), d[0], d[(5 << 20) - 1]), (5 << 20, 1, 2));
        assert!(sp.sparse_bytes >= 4 << 20, "sparse bytes {}", sp.sparse_bytes);
        let l = v.lookup("/link", false).unwrap();
        assert_eq!(v.readlink(&l).unwrap(), "System/f0001");
        assert_eq!(v.lookup("/link", true).unwrap().id, v.lookup("/System/f0001", true).unwrap().id);
        // case-insensitive lookup of a precomposed name
        let u = v.lookup("/CAF\u{c9}.TXT", true).unwrap();
        assert_eq!(v.read_file(&u).unwrap(), b"caf\xc3\xa9");
        std::fs::remove_file(&img).unwrap();
    }
}

/// The allocator is linear, so nothing is written at or past `used_blocks`: `write-stick` relies on this to
/// write only the used prefix of the container.
#[test]
fn nothing_is_written_past_used_blocks() {
    let tree = sample();
    let uuid = apfs_tree_write::parse_uuid("117AD55B-698C-4DC9-BD99-2B66D567A99E").unwrap();
    let img = tmp("prefix.img");
    let o = Opts { size: Some(256 << 20), vol_uuid: uuid, nx_uuid: [7; 16], volname: "M27".into(), case_sensitive: false, role: 0, preboot: None, gpt: false, time: None };
    let r = apfs_tree_write::write(&tree, &img, &o).unwrap();
    assert_eq!(r.part_offset, 0);
    assert_eq!(r.container_blocks, (256 << 20) / 4096);
    assert!(r.used_blocks < r.container_blocks, "{} of {}", r.used_blocks, r.container_blocks);
    let raw = std::fs::read(&img).unwrap();
    assert_eq!(raw.len() as u64, r.container_blocks * 4096);
    let used = (r.used_blocks * 4096) as usize;
    assert!(raw[used..].iter().all(|&b| b == 0), "data past the used prefix");
    assert!(raw[..used].iter().any(|&b| b != 0));
}

#[test]
fn preboot_volume_is_a_second_empty_volume() {
    let tree = sample();
    let img = tmp("preboot.img");
    let mut o = Opts { size: Some(64 << 20), vol_uuid: [3; 16], nx_uuid: [7; 16], volname: "M27".into(), case_sensitive: false, role: 0, preboot: Some([5; 16]), gpt: false, time: None };
    assert!(apfs_tree_write::write(&tree, &img, &o).is_err(), "64 MiB has room for one volume only");
    o.size = Some(1 << 30); // two volume slots; a sparse file, so it costs only what is written
    apfs_tree_write::write(&tree, &img, &o).unwrap();
    let c = Container::open(Box::new(FileAt::open(&img).unwrap())).unwrap();
    let vols = c.volumes().unwrap();
    assert_eq!(vols.iter().map(|v| (v.name.as_str(), v.role)).collect::<Vec<_>>(), [("M27", 0), ("Preboot", ROLE_PREBOOT)]);
    // the system volume is untouched by the second one
    let v = c.open_volume(0).unwrap();
    let f = v.lookup("/System/f0777", true).unwrap();
    assert_eq!(v.read_file(&f).unwrap(), b"file 777\n");
    let pre = c.open_volume(1).unwrap();
    let root = pre.lookup("/", true).unwrap();
    assert!(pre.list_dir(root.id).unwrap().is_empty());
    std::fs::remove_file(&img).unwrap();
}

#[test]
fn manifest_formats_merge() {
    let m = parse_manifest(concat!(
        "{\"p\":\"usr/bin/x\",\"t\":\"f\",\"u\":0,\"g\":0,\"m\":2541,\"x\":{\"com.apple.a\":\"aGk=\"}}\n",
        "{\"path\":\"/usr/bin/x\",\"uid\":5,\"mode\":493,\"flags\":0}\n",
        "System/y\t0\t80\t100644\n",
    ))
    .unwrap();
    let x = &m["usr/bin/x"];
    assert_eq!((x.uid, x.gid, x.mode, x.flags, x.t), (Some(5), Some(0), Some(0o755), Some(0), Some('f')));
    assert_eq!(x.xattrs.as_ref().unwrap()[0].1, b"hi");
    let y = &m["System/y"];
    assert_eq!((y.gid, y.mode, y.t), (Some(80), Some(0o644), Some('f')));
}

/// Two writes of one host tree give the same bytes, even after reading has moved an access time.
#[test]
fn a_pinned_tree_writes_the_same_bytes_twice() {
    let d = std::env::temp_dir().join(format!("anathema-pinned-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    let tree = d.join("tree");
    std::fs::create_dir_all(tree.join("dir")).unwrap();
    std::fs::write(tree.join("dir/file"), b"content").unwrap();
    let write = |name: &str| {
        let (t, _) = anathema_media::apfs_tree::load_pinned(&tree, &Default::default(), Some(1_796_594_400_000_000_000)).unwrap();
        let o = Opts { size: Some(64 << 20), vol_uuid: [3; 16], nx_uuid: [7; 16], volname: "M27".into(), case_sensitive: false, role: 0, preboot: None, gpt: false, time: Some(1) };
        anathema_media::apfs_tree_write::write(&t, &d.join(name), &o).unwrap();
        std::fs::read(d.join(name)).unwrap()
    };
    let first = write("1.img");
    std::fs::File::options()
        .write(true)
        .open(tree.join("dir/file"))
        .unwrap()
        .set_times(std::fs::FileTimes::new().set_accessed(std::time::SystemTime::now()))
        .unwrap();
    assert!(first == write("2.img"), "two writes differ");
    std::fs::remove_dir_all(&d).unwrap();
}
