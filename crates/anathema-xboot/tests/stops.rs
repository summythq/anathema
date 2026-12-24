use anathema_xboot::boot_data::{amfi_pairing, sandbox_pairing};
use anathema_xboot::stops::{Details, Log, ALL, BACK_FOOT, DAMAGED, PAGE_FOOT};
use anathema_xboot::trustlist::{stop_message, Fault};

#[test]
fn every_page_fits_the_text_console_in_plain_words() {
    for stop in ALL {
        let page = stop.to_string();
        assert!(!stop.todo.is_empty());
        for line in page.lines() {
            assert!(line.len() <= 79, "{line}");
        }
        for bad in [';', '\u{2013}', '\u{2014}', '\\'] {
            assert!(!page.contains(bad), "{bad} in {page}");
        }
        for word in ["kext", "kernel", "ESP", "UEFI", "panic", "error"] {
            assert!(!page.contains(word), "{word} in {page}");
        }
    }
}

#[test]
fn a_new_installation_is_the_last_step_after_help_and_says_what_it_erases() {
    for stop in ALL {
        if let Some(at) = stop.todo.iter().position(|s| s.contains("install again")) {
            assert_eq!(at, stop.todo.len() - 1, "{}", stop.happened);
            assert!(stop.todo[at - 1].contains("anathema.summyt.net/help"), "{}", stop.happened);
            assert!(stop.todo[at].starts_with("Only if nothing else helps") && stop.todo[at].contains("with your files on it"));
        }
    }
}

/// Rows a text takes on a console 80 wide, with the row the cursor is left on.
fn rows(text: &str) -> usize {
    text.split('\n').map(|l| l.chars().count().div_ceil(79).max(1)).sum()
}

#[test]
fn pages_and_their_details_fit_80_by_25() {
    for stop in ALL {
        let page = format!("{stop}{PAGE_FOOT}");
        assert!(rows(&page) <= 25, "{} rows\n{page}", rows(&page));
    }
    // the longest reasons the loader has
    let mut details = vec![
        amfi_pairing(&[], true).unwrap_err().to_string(),
        sandbox_pairing(&[], true, &[]).unwrap_err().to_string(),
        format!("the test kext collection is not started: its list of system programs {}. The next start uses the installed one.", Fault::Damaged("its size does not fit the room for it")),
        format!("this system needs processor features this PC does not have. It was built for a processor with: {0}. This one lacks: {0}", "sse3 ssse3 sse41 sse42 popcnt aes avx f16c rdrand"),
    ];
    details.extend([Fault::Missing, Fault::Empty, Fault::Damaged("its size does not fit the room for it")].map(stop_message));
    for d in &details {
        let screen = format!("{}{BACK_FOOT}", Details(d));
        assert!(rows(&screen) <= 25, "{} rows\n{screen}", rows(&screen));
        assert!(screen.lines().all(|l| l.chars().count() <= 79), "{screen}");
        let words = |t: &str| t.split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(words(&screen).contains(&words(d)), "nothing is lost: {screen}");
    }
}

#[test]
fn the_log_keeps_the_reason_and_the_advice_on_two_lines() {
    let line = Log(&DAMAGED, "not a 64-bit mach-o").to_string();
    assert_eq!(line.lines().count(), 2);
    assert!(line.contains("not a 64-bit mach-o") && line.contains("Restart the PC"));
}
