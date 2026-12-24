//! Which of the loaders left on a boot partition starts nothing any more, because its system was deleted or erased with
//! the partition it was on. A boot partition is never deleted and nothing on another system's is changed, so the files
//! stay: they only have to leave the start menu's settings and the boot list. A system that may still start stays in both,
//! so everything here answers "no" when in doubt.

/// What one partition can be to a system, from what was read in it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Holds {
    pub windows: bool,
    pub linux: bool,
}

/// A system needs at least this much for itself.
const SYSTEM_MIN: u64 = 4 << 30;

/// Partition types that a PC or a system uses beside the one it is installed in: EFI system, Microsoft reserved, Windows
/// recovery, BIOS boot.
const BESIDE: [&str; 4] = ["C12A7328-F81F-11D2-BA4B-00A0C93EC93B", "E3C9E316-0B5C-4DB8-817D-F92DF00215AE", "DE94BBA4-06D1-4D40-A16A-BFD50179D6AC", "21686148-6449-6E6F-744E-656564454649"];

fn linux_fs(fs: &str) -> bool {
    matches!(fs, "ext4" | "ext3" | "Btrfs" | "XFS" | "F2FS" | "LVM" | "encrypted (LUKS)")
}

/// What a partition that STAYS could be home to. `windows`: for NTFS, whether a Windows folder was found in it, None when
/// the look did not get to the end. `fs` is empty when nothing was recognised, `zeros` then says whether it looks empty.
pub fn could_hold(kind: &str, fs: &str, windows: Option<bool>, zeros: bool, size: u64) -> Holds {
    if BESIDE.iter().any(|k| k.eq_ignore_ascii_case(kind)) || size < SYSTEM_MIN {
        return Holds::default();
    }
    let unknown = fs.is_empty() && !zeros;
    Holds { windows: unknown || fs == "BitLocker" || fs == "NTFS" && windows != Some(false), linux: unknown || linux_fs(fs) }
}

/// What a partition that GOES may have held. Only what was seen counts here, not what nobody can tell.
pub fn may_have_held(fs: &str, windows: Option<bool>) -> Holds {
    Holds { windows: fs == "BitLocker" || fs == "NTFS" && windows != Some(false), linux: linux_fs(fs) }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Gone {
    /// file system ids of what goes
    pub ids: Vec<String>,
    pub held: Holds,
    /// the partitions that go, by their id in the table
    pub partitions: Vec<[u8; 16]>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Left {
    pub ids: Vec<String>,
    pub could_hold: Holds,
    /// something that stays can't be looked into (locked, LVM, not recognised, not read): an id may be in there
    pub hidden: bool,
}

/// The id of the file system or locked volume that begins at `start`, as a boot configuration would name it.
pub fn id_at(f: &std::fs::File, start: u64, fs: &str) -> Option<String> {
    use std::os::unix::fs::FileExt;
    let binary = |at: u64| {
        let mut b = [0u8; 16];
        f.read_exact_at(&mut b, start + at).ok()?;
        let h: String = b.iter().map(|x| format!("{x:02x}")).collect();
        (b != [0; 16]).then(|| format!("{}-{}-{}-{}-{}", &h[..8], &h[8..12], &h[12..16], &h[16..20], &h[20..]))
    };
    match fs {
        "ext4" | "ext3" | "ext2" => binary(1024 + 104),
        "Btrfs" => binary(0x1_0020),
        "XFS" => binary(32),
        "encrypted (LUKS)" => {
            let mut b = [0u8; 40];
            f.read_exact_at(&mut b, start + 168).ok()?;
            ids_in(&String::from_utf8_lossy(&b)).pop()
        }
        _ => None,
    }
}

impl Gone {
    /// As it is kept on our boot partition, for when the start order is chosen again later.
    pub fn to_text(&self) -> String {
        let mut out: String = self.ids.iter().map(|i| format!("id={i}\n")).collect();
        for (there, word) in [(self.held.windows, "windows\n"), (self.held.linux, "linux\n")] {
            if there {
                out.push_str(word);
            }
        }
        out
    }

    pub fn from_text(text: &str) -> Gone {
        let ids = text.lines().filter_map(|l| l.strip_prefix("id=")).map(str::to_string).collect();
        let has = |w: &str| text.lines().any(|l| l == w);
        Gone { ids, held: Holds { windows: has("windows"), linux: has("linux") }, partitions: vec![] }
    }

    pub fn is_nothing(&self) -> bool {
        self.ids.is_empty() && self.held == Holds::default() && self.partitions.is_empty()
    }
}

/// The folder of a loader file under EFI, in lower case: "ubuntu" for `\EFI\ubuntu\shimx64.efi`.
pub fn folder(path: &str) -> Option<String> {
    let mut parts = path.split(['\\', '/']).filter(|p| !p.is_empty());
    (parts.next()?.eq_ignore_ascii_case("EFI")).then_some(())?;
    let name = parts.next()?;
    parts.next()?;
    Some(name.to_ascii_lowercase())
}

/// The file system ids a GRUB configuration names (`search.fs_uuid X`, `search --fs-uuid --set=root X`).
pub fn ids_in(config: &str) -> Vec<String> {
    let is_id = |w: &str| w.len() == 36 && w.bytes().enumerate().all(|(i, b)| if matches!(i, 8 | 13 | 18 | 23) { b == b'-' } else { b.is_ascii_hexdigit() });
    let mut out: Vec<String> = config.split(|c: char| !(c.is_ascii_hexdigit() || c == '-')).filter(|w| is_id(w)).map(str::to_ascii_lowercase).collect();
    out.sort();
    out.dedup();
    out
}

/// Whether no partition that can be seen is one this loader could start. Without `starts_nothing` this takes nothing
/// away: the deletion may have been before a power cut, and then nobody remembers it. Such a loader is only chosen for the
/// start menu when there is no better one.
pub fn finds_nothing(folder: &str, config: Option<&str>, left: &Left) -> bool {
    let named = config.map(ids_in).unwrap_or_default();
    if !named.is_empty() {
        return !left.hidden && !named.iter().any(|i| left.ids.contains(i));
    }
    match folder.to_ascii_lowercase().as_str() {
        "microsoft" => !left.could_hold.windows,
        "ubuntu" | "fedora" | "debian" | "opensuse" | "arch" | "pop" | "systemd" => !left.could_hold.linux,
        _ => false,
    }
}

/// Whether the loader in this folder under EFI starts nothing once `gone` is gone. A loader that names the file system it
/// needs is judged by that alone. One that names none is judged by what kind of system it starts: it starts nothing when
/// something of that kind goes and no partition of any drive is left that could hold one.
pub fn starts_nothing(folder: &str, config: Option<&str>, gone: &Gone, left: &Left) -> bool {
    let named = config.map(ids_in).unwrap_or_default();
    if !named.is_empty() {
        return named.iter().any(|i| gone.ids.contains(i)) && !named.iter().any(|i| left.ids.contains(i));
    }
    match folder.to_ascii_lowercase().as_str() {
        "microsoft" => gone.held.windows && !left.could_hold.windows,
        "ubuntu" | "fedora" | "debian" | "opensuse" | "arch" | "pop" | "systemd" => gone.held.linux && !left.could_hold.linux,
        // OpenCore, and every loader we don't know, may start anything
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DATA: &str = "EBD0A0A2-B9E5-4433-87C0-68B6B72699C7";
    const LINUX: &str = "0FC63DAF-8483-4772-8E79-3D69D8477DE4";
    const RECOVERY: &str = "DE94BBA4-06D1-4D40-A16A-BFD50179D6AC";
    const BIG: u64 = 100 << 30;
    const A: &str = "11111111-2222-3333-4444-555555555555";
    const B: &str = "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee";

    fn gone(ids: &[&str], windows: bool, linux: bool) -> Gone {
        Gone { ids: ids.iter().map(|s| s.to_string()).collect(), held: Holds { windows, linux }, partitions: vec![] }
    }
    fn left(ids: &[&str], windows: bool, linux: bool) -> Left {
        Left { ids: ids.iter().map(|s| s.to_string()).collect(), could_hold: Holds { windows, linux }, hidden: false }
    }

    #[test]
    fn a_loader_that_names_its_file_system_is_judged_by_that() {
        let ubuntu = format!("search.fs_uuid {} root hd0,gpt2\nset prefix=($root)'/boot/grub'\n", B.to_uppercase());
        let fedora = format!("search --no-floppy --root-dev-only --fs-uuid --set=dev {A}\n");
        // two Linux systems, the second is deleted: its loader goes, the first one's stays
        let (g, l) = (gone(&[B], false, true), left(&[A], false, true));
        assert!(starts_nothing("ubuntu", Some(&ubuntu), &g, &l));
        assert!(!starts_nothing("fedora", Some(&fedora), &g, &l));
        // a copy of the file system is still there
        assert!(!starts_nothing("ubuntu", Some(&ubuntu), &g, &left(&[B], false, true)));
        // it names one that was not deleted and is not seen (inside something locked, or on a drive that is hidden)
        assert!(!starts_nothing("fedora", Some(&fedora), &g, &left(&[], false, false)));
    }

    #[test]
    fn a_loader_that_names_nothing_goes_only_with_the_last_place_for_its_system() {
        let windows = gone(&[], true, false);
        assert!(starts_nothing("Microsoft", None, &windows, &left(&[], false, true)));
        assert!(!starts_nothing("Microsoft", None, &windows, &left(&[], true, false)), "another place could hold a Windows");
        assert!(!starts_nothing("Microsoft", None, &gone(&[], false, true), &left(&[], false, false)), "nothing of its kind went");
        assert!(starts_nothing("arch", Some("set timeout=5"), &gone(&[B], false, true), &left(&[], true, false)));
        for unknown in ["OC", "refind", "something"] {
            assert!(!starts_nothing(unknown, None, &gone(&[], true, true), &left(&[], false, false)), "{unknown}");
        }
    }

    #[test]
    fn after_a_cut_a_loader_that_finds_nothing_is_only_passed_over() {
        let ubuntu = format!("search.fs_uuid {B} root");
        let l = left(&[A], false, true);
        assert!(finds_nothing("ubuntu", Some(&ubuntu), &l) && !starts_nothing("ubuntu", Some(&ubuntu), &Gone::default(), &l), "nothing is removed for it");
        assert!(!finds_nothing("debian", Some(&format!("search.fs_uuid {A} root")), &l));
        assert!(!finds_nothing("ubuntu", Some(&ubuntu), &Left { hidden: true, ..l.clone() }), "it may be inside something locked");
        assert!(finds_nothing("Microsoft", None, &l) && !finds_nothing("ubuntu", None, &l) && !finds_nothing("OC", None, &l));
    }

    #[test]
    fn what_stays_and_could_hold_a_system() {
        let w = |fs: &str, windows| could_hold(DATA, fs, windows, false, BIG).windows;
        assert!(w("NTFS", Some(true)) && w("NTFS", None) && w("BitLocker", None) && w("", None), "any doubt counts");
        assert!(!w("NTFS", Some(false)) && !w("ext4", None), "a data partition");
        assert_eq!(could_hold(DATA, "", None, true, BIG), Holds::default(), "empty");
        assert_eq!(could_hold(RECOVERY, "NTFS", None, false, BIG), Holds::default(), "not where Windows is installed");
        assert_eq!(could_hold(LINUX, "ext4", None, false, 1 << 30), Holds::default(), "too small for a system");
        assert!(could_hold(LINUX, "encrypted (LUKS)", None, false, BIG).linux);
        assert!(!may_have_held("", None).windows && !may_have_held("NTFS", Some(false)).windows && may_have_held("BitLocker", None).windows);
    }

    #[test]
    fn what_went_is_read_back_as_it_was_kept() {
        let g = gone(&[A, B], true, false);
        assert_eq!(Gone::from_text(&g.to_text()), g);
        assert!(Gone::from_text("").is_nothing());
    }

    #[test]
    fn ids_are_read_where_the_file_systems_keep_them() {
        let path = std::env::temp_dir().join(format!("anathema-gone-{}", std::process::id()));
        let mut b = vec![0u8; 128 * 1024];
        b[1128..1144].copy_from_slice(&[0x11, 0x11, 0x11, 0x11, 0x22, 0x22, 0x33, 0x33, 0x44, 0x44, 0x55, 0x55, 0x55, 0x55, 0x55, 0x55]);
        b[168..204].copy_from_slice(B.as_bytes());
        std::fs::write(&path, &b).unwrap();
        let f = std::fs::File::open(&path).unwrap();
        assert_eq!(id_at(&f, 0, "ext4"), Some(A.to_string()));
        assert_eq!(id_at(&f, 0, "encrypted (LUKS)"), Some(B.to_string()));
        assert_eq!(id_at(&f, 0, "XFS"), None, "all zeros");
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn folders_and_ids() {
        assert_eq!(folder("\\EFI\\Ubuntu\\shimx64.efi"), Some("ubuntu".into()));
        assert_eq!(folder("EFI/Microsoft/Boot/bootmgfw.efi"), Some("microsoft".into()));
        assert_eq!(folder("\\vmlinuz.efi"), None);
        assert_eq!(folder("\\EFI\\linux.efi"), None);
        assert_eq!(ids_in(&format!("x {A} {A} deadbeef 1234-5678")), vec![A.to_string()]);
    }
}
