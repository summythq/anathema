use anathema_xboot::early::{sequence, Journal};

#[test]
fn previous_boot_survives_restarts_and_interrupted_writes() {
    let mut files = [vec![], vec![], vec![]];
    let mut journal = Journal::new([&[], &[], &[]]);
    for stage in ["first", "second", "third"] {
        assert!(journal.checkpoint(format_args!("{stage}"), |i, bytes| {
            files[i] = bytes.to_vec();
            true
        }));
    }
    assert_eq!(sequence(&files[0]), Some(3));
    let mut next = Journal::new(files.each_ref().map(Vec::as_slice));
    for stage in ["start", "before kernel", "before graphics"] {
        assert!(next.checkpoint(format_args!("{stage}"), |i, bytes| {
            files[i] = bytes.to_vec();
            true
        }));
    }
    assert!(!next.checkpoint(format_args!("interrupted"), |i, bytes| {
        files[i] = bytes[..bytes.len() - 3].to_vec();
        false
    }));
    assert_eq!(
        files.each_ref().map(|v| sequence(v)),
        [Some(3), Some(6), None]
    );
    assert!(std::str::from_utf8(&files[1])
        .unwrap()
        .contains("start\nbefore kernel\nbefore graphics"));
    files[1][5] ^= 1;
    assert_eq!(sequence(&files[1]), None);
}
