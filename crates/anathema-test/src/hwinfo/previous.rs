//! Extract only the structured, previous-run fields from a warm-reset report.

use anathema_xboot::report::CHECKPOINTS;
use anyhow::{bail, Context, Result};
use std::fs::File;
use std::io::Read;
use std::path::Path;

/// The machine running hwinfo may differ from the machine that produced the report.
pub fn previous_boot(path: &Path) -> Result<String> {
    // The header precedes the checkpoint table and potentially large, private logs.
    let file = File::open(path).context("cannot open --boot-report file")?;
    let mut header = Vec::new();
    file.take(16 * 1024)
        .read_to_end(&mut header)
        .context("cannot read --boot-report file")?;
    summarize(&String::from_utf8_lossy(&header))
}

fn summarize(text: &str) -> Result<String> {
    let mut lines = text.trim_start_matches('\u{feff}').lines();
    if lines.next() != Some("# Anathema boot report") {
        bail!("expected xboot report.txt from a warm reset");
    }

    enum Section {
        Header,
        Settings,
        Outcome,
    }
    let mut section = Section::Header;
    let mut trials = None;
    let mut args = None;
    let mut checkpoint = None;
    for line in lines {
        if line.starts_with("## ") {
            section = match (section, line) {
                (Section::Header, "## Machine (observed at report time)") => Section::Header,
                (Section::Header, "## Previous boot settings") => Section::Settings,
                (Section::Header | Section::Settings, "## How the previous run ended") => {
                    Section::Outcome
                }
                // Never search panic text, kernel output or other sections for lookalike fields.
                _ => break,
            };
        } else if matches!(section, Section::Outcome) {
            if line == "No checkpoint was entered." {
                checkpoint = Some("none entered");
            } else if let Some(name) = line.strip_prefix("Last checkpoint entered: ") {
                checkpoint = Some(
                    CHECKPOINTS
                        .iter()
                        .copied()
                        .find(|&known| known == name)
                        .unwrap_or("unknown or custom checkpoint"),
                );
            }
            if checkpoint.is_some() {
                break;
            }
        } else if matches!(section, Section::Settings) {
            if let Some(flags) = line.strip_prefix("xargs-try: ") {
                let (a, k) = flags
                    .split_once(", xkc-try: ")
                    .context("invalid trial flags")?;
                if trials.is_some() || !matches!(a, "yes" | "no") || !matches!(k, "yes" | "no") {
                    bail!("invalid or repeated trial flags");
                }
                trials = Some(format!("xargs-try={a}, xkc-try={k}"));
            } else if let Some(values) = line.strip_prefix("boot args (selected):") {
                if args.is_some() {
                    bail!("repeated boot settings");
                }
                args = Some(selected_args(values)?);
            }
        }
    }
    let checkpoint =
        checkpoint.context("incomplete boot report: missing previous-run checkpoint status")?;
    Ok(format!(
        "### Previous boot (saved report)\n\
         - **Image / commit and macOS build:** [fill in]\n\
         - **Trial files:** {}\n\
         - **Selected boot arguments:** {}\n\
         - **Last kernel checkpoint:** {checkpoint}\n\
         - **Last screen or action observed:** [fill in]\n",
        trials.as_deref().unwrap_or("unavailable"),
        args.as_deref().unwrap_or("unavailable"),
    ))
}

fn selected_args(values: &str) -> Result<String> {
    let mut selected = Vec::new();
    for key in ["cpus", "anfb", "serial"] {
        let mut matches = values
            .split_ascii_whitespace()
            .filter_map(|token| token.split_once('='))
            .filter(|(name, _)| *name == key);
        if let Some((_, value)) = matches.next() {
            // Do not attach the parse error's input or echo unrecognized arguments.
            let Ok(n) = value.parse::<u32>() else {
                bail!("invalid numeric boot setting");
            };
            if matches.next().is_some() {
                bail!("duplicate numeric boot setting");
            }
            selected.push(format!("{key}={n}"));
        }
    }
    Ok(if selected.is_empty() {
        "none set".into()
    } else {
        selected.join(" ")
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use anathema_xboot::boot_data::init_boot_args;
    use anathema_xboot::report::{boot_context, previous_context, HDR_CONTEXT, HDR_TRAMPS};

    fn report(settings: &str, outcome: &str) -> String {
        format!(
            "# Anathema boot report\n## Machine (observed at report time)\nfirmware: private\n\
             ## Previous boot settings\n{settings}\n\n## How the previous run ended\n\
             No reset hook ran.\n{outcome}\n\n## Checkpoints (boot path, roughly in order)\n\
             ## Panic text\nprivate\n## How the previous run ended\nLast checkpoint entered: _tsc_init\n"
        )
    }

    #[test]
    fn accepts_xboot_saved_context_with_bom_and_crlf() {
        let ba = init_boot_args("cpus=4 serial=3 anfb=0 boot-uuid=private", 0, 0, 0, 0, 0, 0);
        let mut header = vec![0; HDR_TRAMPS as usize];
        let saved = boot_context(&ba, true, false);
        header[HDR_CONTEXT..HDR_CONTEXT + saved.len()].copy_from_slice(&saved);
        let note = previous_context(&header).unwrap();
        let text = report(&note, "Last checkpoint entered: _i386_init");
        let summary = summarize(&format!("\u{feff}{}", text.replace('\n', "\r\n"))).unwrap();
        assert!(summary.contains("xargs-try=yes, xkc-try=no"));
        assert!(summary.contains("cpus=4 anfb=0 serial=3"));
        assert!(summary.contains("_i386_init"));
        assert!(!summary.contains("_tsc_init"));
        assert!(!summary.contains("private"));
    }

    #[test]
    fn distinguishes_absent_header_from_empty_selection() {
        let none = "No checkpoint was entered.";
        let old = summarize(&report("Unavailable in the saved log header.", none)).unwrap();
        assert!(old.contains("arguments:** unavailable"));
        assert!(old.contains("none entered"));
        let empty = summarize(&report("boot args (selected):", none)).unwrap();
        assert!(empty.contains("arguments:** none set"));
    }

    #[test]
    fn never_copies_unrecognized_fields_or_checkpoint_names() {
        let text = report(
            "boot args (selected): private=value cpus=2\ncommand line: private",
            "Last checkpoint entered: _private_identifier",
        );
        let summary = summarize(&text).unwrap();
        assert!(summary.contains("cpus=2"));
        assert!(summary.contains("unknown or custom"));
        assert!(!summary.contains("private"));
    }

    #[test]
    fn rejects_bad_numbers_and_ambiguous_fields_without_echoing_input() {
        for settings in [
            "boot args (selected): serial=private",
            "boot args (selected): cpus=4294967296",
            "boot args (selected): cpus=1 cpus=2",
            "boot args (selected):\nboot args (selected): cpus=1",
            "xargs-try: yes, xkc-try: private",
        ] {
            let err = summarize(&report(settings, "No checkpoint was entered.")).unwrap_err();
            assert!(!err.to_string().contains("private"));
        }
    }

    #[test]
    fn never_rescues_missing_checkpoint_from_log_text() {
        assert!(summarize(&report("", "")).is_err());
        assert!(summarize("anathema-xboot boot log\ncommand line: private").is_err());
    }
}
