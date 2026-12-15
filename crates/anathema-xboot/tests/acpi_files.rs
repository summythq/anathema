use anathema_xboot::acpi::acpi_sum;

#[test]
fn file_tables_are_checked_and_listed_in_a_new_xsdt() {
    use anathema_xboot::acpi::{check_file_table, xsdt_block_len, xsdt_with_tables, FILE_TABLE_MAX};

    let table = |len: usize| {
        let mut t = vec![0x5au8; len];
        t[..4].copy_from_slice(b"SSDT");
        t[4..8].copy_from_slice(&(len as u32).to_le_bytes());
        t[9] = 0;
        t[9] = acpi_sum(&t);
        t
    };
    let good = table(100);
    assert_eq!(check_file_table(&good), Ok(()));
    assert!(check_file_table(&good[..20]).is_err());
    assert!(check_file_table(&good[..99]).is_err(), "truncated file");
    let mut bad = good.clone();
    bad[50] ^= 1;
    assert_eq!(check_file_table(&bad), Err("bad checksum"));
    let mut text = good.clone();
    text[..4].copy_from_slice(b"/* a");
    assert!(check_file_table(&text).is_err(), "a .dsl saved as .aml");
    assert_eq!(check_file_table(&table(FILE_TABLE_MAX)), Ok(()));
    assert!(check_file_table(&table(FILE_TABLE_MAX + 1)).is_err());

    let mut xsdt = vec![0u8; 44];
    xsdt[..4].copy_from_slice(b"XSDT");
    xsdt[4..8].copy_from_slice(&44u32.to_le_bytes());
    xsdt[36..44].copy_from_slice(&0x1000_0000u64.to_le_bytes());
    xsdt[9] = acpi_sum(&xsdt);
    let other = table(64);
    let tables: [&[u8]; 2] = [&good, &other];
    let base = 0x7000_0000u64;
    let block = xsdt_with_tables(&xsdt, &tables, base).unwrap();
    assert_eq!(block.len(), xsdt_block_len(xsdt.len(), &tables));
    assert_eq!(u32::from_le_bytes(block[4..8].try_into().unwrap()), 60);
    assert_eq!(block[..60].iter().fold(0u8, |a, &b| a.wrapping_add(b)), 0);
    assert_eq!(&block[36..44], &xsdt[36..44], "firmware entries stay first");
    for (i, t) in tables.iter().enumerate() {
        let at = u64::from_le_bytes(block[44 + 8 * i..52 + 8 * i].try_into().unwrap());
        assert_eq!(at % 64, 0);
        let off = (at - base) as usize;
        assert_eq!(&block[off..off + t.len()], *t);
    }
    assert!(xsdt_with_tables(b"BAD!", &tables, base).is_none());
}

#[test]
fn saved_firmware_tables_are_told_from_added_ones() {
    use anathema_xboot::acpi::{is_saved_table, saved_table_name};

    let table = |sig: &[u8; 4], id: &[u8; 8]| {
        let mut t = vec![0u8; 40];
        t[..4].copy_from_slice(sig);
        t[16..24].copy_from_slice(id);
        t
    };
    let (dsdt, cpu) = (table(b"DSDT", b"A M I\0\0\0"), table(b"SSDT", b"Cpu0Ist\0"));
    assert_eq!(saved_table_name(&dsdt, 0), "DSDT.aml");
    assert_eq!(saved_table_name(&cpu, 3), "SSDT-3-Cpu0Ist.aml");
    assert_eq!(saved_table_name(&table(b"SSDT", b"A M I\0\0\0"), 12), "SSDT-12-AMI.aml");

    // what older loaders left in \anathema\acpi, in any letter case FAT gives back
    assert!(is_saved_table("DSDT.aml", &dsdt));
    assert!(is_saved_table("SSDT-3-Cpu0Ist.aml", &cpu));
    assert!(is_saved_table("ssdt-3-cpu0ist.AML", &cpu));
    let dash = table(b"SSDT", b"xh-cmls4");
    assert!(is_saved_table(&saved_table_name(&dash, 7), &dash));
    let blank = table(b"SSDT", &[0; 8]);
    assert!(is_saved_table(&saved_table_name(&blank, 0), &blank));

    // what people add themselves
    for name in ["SSDT-EC.aml", "SSDT-3.aml", "SSDT-3-EC.aml", "3-Cpu0Ist.aml", "Cpu0Ist.aml", "DSDT.aml", ".aml", "a", "é.ml"] {
        assert!(!is_saved_table(name, &cpu), "{name}");
    }
    assert!(!is_saved_table("SSDT-0-x.aml", b"SSDT"), "cut short");
}

/// A stick: the folders the loader keeps tables in.
#[derive(Default)]
struct Dir(&'static str, std::collections::BTreeMap<String, Vec<u8>>, usize);

impl anathema_xboot::acpi::TableDir for Dir {
    fn path(&self) -> &str {
        self.0
    }
    fn names(&mut self) -> Vec<String> {
        self.1.keys().cloned().collect()
    }
    fn read(&mut self, name: &str) -> Option<Vec<u8>> {
        self.1.get(name).cloned()
    }
    fn write(&mut self, name: &str, data: &[u8]) -> Result<(), String> {
        self.2 += 1;
        self.1.insert(name.into(), data.into());
        Ok(())
    }
    fn remove(&mut self, name: &str) -> Result<(), String> {
        self.1.remove(name).map(|_| ()).ok_or("not there".into())
    }
}

#[test]
fn a_stick_never_carries_one_pcs_tables_to_another() {
    use anathema_xboot::acpi::{save_firmware_tables, saved_table_name, tables_to_add};

    let table = |sig: &[u8; 4], id: &[u8; 8], body: u8| {
        let mut t = vec![body; 60];
        t[..4].copy_from_slice(sig);
        t[4..8].copy_from_slice(&60u32.to_le_bytes());
        t[16..24].copy_from_slice(id);
        t[9] = 0;
        t[9] = acpi_sum(&t);
        t
    };
    let dsdt = table(b"DSDT", b"BOARD\0\0\0", 1);
    let (a, a_new, b) = (table(b"SSDT", b"FAKEAAAA", 2), table(b"SSDT", b"FAKEAAAA", 3), table(b"SSDT", b"FAKEBBBB", 4));
    let user = table(b"SSDT", b"FAKEUSER", 5);
    fn pc<'a>(dsdt: &'a [u8], ssdts: &[&'a [u8]]) -> Vec<(String, &'a [u8])> {
        let ssdts = ssdts.iter().enumerate().map(|(i, t)| (saved_table_name(t, i), *t));
        std::iter::once((String::from("DSDT.aml"), dsdt)).chain(ssdts).collect()
    }
    let holds = |d: &Dir, pc: &[(String, &[u8])]| d.1.len() == pc.len() && pc.iter().all(|(n, t)| d.1.get(n).is_some_and(|x| x == t));

    let (mut saved, mut added) = (Dir("saved", Default::default(), 0), Dir("acpi", Default::default(), 0));
    let pcs = [pc(&dsdt, &[&a]), pc(&dsdt, &[&b]), pc(&dsdt, &[&a_new]), pc(&dsdt, &[&b, &a]), pc(&dsdt, &[])];
    for p in &pcs {
        assert!(!save_firmware_tables(&mut saved, p).is_empty());
        assert!(holds(&saved, p), "the saved tables are this PC's and no others");
        let writes = saved.2;
        assert!(save_firmware_tables(&mut saved, p).is_empty(), "nothing to say on the next boot");
        assert_eq!(saved.2, writes, "and nothing written");
        assert!(tables_to_add(&mut added).0.is_empty());
    }

    // a stick an older loader started on PC A, with a table its owner added
    for (n, t) in &pcs[0] {
        added.1.insert(n.clone(), t.to_vec());
    }
    added.1.insert("SSDT-USER.aml".into(), user.clone());
    added.1.insert("notes.txt".into(), b"x".to_vec());
    let (tables, note) = tables_to_add(&mut added);
    assert_eq!(tables, [user], "{note}");
    assert_eq!(note.matches("skipped: a firmware table an older loader saved").count(), 2, "{note}");
    assert_eq!(added.1.len(), 4, "the owner's folder is left as it is");
}
