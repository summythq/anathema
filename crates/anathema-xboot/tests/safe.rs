//! `\anathema\xargs-safe.txt`: which starts take the safe arguments.

use anathema_xboot::safe::{next, FULL, RETRY, SAFE, SAFE_ONCE};

#[test]
fn a_good_start_stays_full() {
    // macOS removed the mark, or there never was one, or it is not ours
    assert_eq!(next(None), (false, FULL));
    assert_eq!(next(Some(b"")), (false, FULL));
    assert_eq!(next(Some(b"x")), (false, FULL));
}

#[test]
fn bad_ends_in_a_row() {
    // nobody ever touches the mark: full, safe, full once more, then safe for good
    let mut mark: Option<Vec<u8>> = None;
    let mut took = Vec::new();
    for _ in 0..6 {
        let (safe, m) = next(mark.as_deref());
        took.push(safe);
        mark = Some(vec![m]);
    }
    assert_eq!(took, [false, true, false, true, true, true]);
}

#[test]
fn a_newline_from_an_editor_does_not_matter() {
    assert_eq!(next(Some(b"4\n")), (true, SAFE));
    assert_eq!(next(Some(&[SAFE_ONCE, b'\n'])), (false, RETRY));
}
