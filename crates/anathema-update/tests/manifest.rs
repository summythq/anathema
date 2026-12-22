mod common;
use anathema_update::manifest::*;
use common::*;
use serde_json::{json, Value};

fn good() -> Value {
    serde_json::from_slice(&manifest_json("0.2.0", Some("0.1.0"), &standard_update())).unwrap()
}

fn rejects(v: Value) -> String {
    parse(&serde_json::to_vec(&v).unwrap()).expect_err("should be rejected")
}

#[test]
fn good_manifest_parses() {
    let m = parse(&serde_json::to_vec(&good()).unwrap()).unwrap();
    assert_eq!(m.version, "0.2.0");
    assert_eq!(m.min_from.as_deref(), Some("0.1.0"));
    assert_eq!(m.files.len(), 3);
    // min_from is optional
    let mut v = good();
    v.as_object_mut().unwrap().remove("min_from");
    assert!(parse(&serde_json::to_vec(&v).unwrap()).unwrap().min_from.is_none());
}

#[test]
fn rejects_bad_format_and_version() {
    let mut v = good();
    v["format"] = json!(2);
    rejects(v);
    for bad in ["1.2", "1.2.3.4", "a.b.c", "01.2.3", "1.2.-3", "", "1.2.3-beta"] {
        let mut v = good();
        v["version"] = json!(bad);
        rejects(v);
    }
    let mut v = good();
    v["min_from"] = json!("x");
    rejects(v);
}

#[test]
fn rejects_bad_targets() {
    for bad in [
        "esp:../etc/passwd",
        "esp:anathema/../x",
        "esp:anathema/..",
        "esp:anathema/.",
        "esp:EFI/BOOT/other.efi",
        "esp:EFI/BOOT/bootx64.efi",
        "esp:anathema/sub/x",
        "esp:/anathema/x",
        "root:/System/x",
        "anathema/x",
        "esp:anathema/update-pending",
        "esp:anathema/x.prev",
        "esp:anathema/x.new",
        "esp:anathema/x.prev-absent",
        // FAT ignores case, and the drivers folder is not a file
        "esp:anathema/Update-Pending",
        "esp:anathema/UPDATE-ROLLED-BACK",
        "esp:anathema/x.PREV",
        "esp:anathema/x.New",
        "esp:anathema/drivers",
        "esp:anathema/wanted",
        "esp:anathema/Wanted-Build.txt",
        "esp:anathema/Drivers",
        "esp:anathema/bad name",
        "esp:anathema/",
        "esp:anathema/aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
    ] {
        let mut v = good();
        v["files"][1]["target"] = json!(bad);
        rejects(v);
    }
    // 40 characters is fine
    let mut v = good();
    v["files"][1]["target"] = json!(format!("esp:anathema/{}", "a".repeat(40)));
    assert!(parse(&serde_json::to_vec(&v).unwrap()).is_ok());
}

#[test]
fn rejects_bad_files() {
    for bad in ["../x", "a/b", "", "..", "a b", "manifest.json", "manifest.json.sig"] {
        let mut v = good();
        v["files"][1]["name"] = json!(bad);
        rejects(v);
    }
    let mut v = good();
    v["files"][1]["name"] = json!("a".repeat(65));
    rejects(v);
    let mut v = good();
    v["files"][1]["sha256"] = json!("ABCD");
    rejects(v);
    let mut v = good();
    v["files"][1]["sha256"] = json!("A".repeat(64));
    rejects(v);
    let mut v = good();
    v["files"][1]["component"] = json!("firmware");
    rejects(v);
    let mut v = good();
    v["files"][1]["size"] = json!(256u64 * 1024 * 1024 + 1);
    rejects(v);
    let mut v = good();
    v["files"][1]["size"] = json!(256u64 * 1024 * 1024);
    assert!(parse(&serde_json::to_vec(&v).unwrap()).is_ok());
    // duplicates, case-insensitively
    let mut v = good();
    v["files"][1]["name"] = json!("bootx64.efi");
    rejects(v);
    let mut v = good();
    v["files"][2]["target"] = json!("esp:anathema/XKC.BIN");
    rejects(v);
    // empty and too many
    let mut v = good();
    v["files"] = json!([]);
    rejects(v);
    let mut v = good();
    v["files"] = json!((0..33)
        .map(|i| json!({"name":format!("f{i}"),"target":format!("esp:anathema/f{i}"),"sha256":"0".repeat(64),"size":1,"component":"other"}))
        .collect::<Vec<_>>());
    rejects(v);
    assert!(parse(b"not json").is_err());
}

#[test]
fn version_compare() {
    assert!(is_newer("0.10.0", "0.9.9").unwrap());
    assert!(is_newer("1.0.0", "0.99.99").unwrap());
    assert!(!is_newer("0.2.0", "0.2.0").unwrap());
    assert!(!is_newer("0.1.9", "0.2.0").unwrap());
    assert!(at_least("0.2.0", "0.2.0").unwrap());
    assert!(!at_least("0.1.9", "0.2.0").unwrap());
}

#[test]
fn signatures() {
    let m = manifest_json("0.2.0", None, &standard_update());
    let vk = key().verifying_key();
    let sig = sign_b64(&m);
    verify_signature(&m, sig.as_bytes(), &vk).unwrap();
    verify_signature(&m, sig.trim().as_bytes(), &vk).unwrap(); // no trailing newline

    let mut flipped = m.clone();
    flipped[10] ^= 1;
    assert!(verify_signature(&flipped, sig.as_bytes(), &vk).is_err());

    let other = ed25519_dalek::SigningKey::from_bytes(&[9u8; 32]).verifying_key();
    assert!(verify_signature(&m, sig.as_bytes(), &other).is_err());

    assert!(verify_signature(&m, b"!!!not base64!!!", &vk).is_err());
    assert!(verify_signature(&m, b"AAAA", &vk).is_err()); // wrong length
    assert!(verify_signature(&m, &[0xff, 0xfe], &vk).is_err());
    assert!(verify_signature(&m, b"", &vk).is_err());
}

#[test]
fn embedded_key_is_valid() {
    let k = anathema_update::embedded_key();
    assert_eq!(k.to_bytes().len(), 32);
}

fn app() -> Value {
    json!({"format":1,"kind":"app","version":"0.2.0","files":[
        {"name":"Anathema.app.tar","target":"app:Anathema.app","component":"app","sha256":"0".repeat(64),"size":10}]})
}

#[test]
fn an_app_manifest_is_exactly_one_app_tar() {
    let m = parse(&serde_json::to_vec(&app()).unwrap()).unwrap();
    assert_eq!(m.kind.as_deref(), Some("app"));
    assert!(parse(&serde_json::to_vec(&good()).unwrap()).unwrap().kind.is_none());
    for (field, bad) in [
        ("name", "Other.app.tar"),
        ("target", "app:Other.app"),
        ("target", "esp:anathema/x"),
        ("target", "app:Anathema.app/x"),
        ("component", "other"),
        ("sha256", "abc"),
    ] {
        let mut v = app();
        v["files"][0][field] = json!(bad);
        rejects(v);
    }
    let mut v = app();
    v["files"][0]["size"] = json!(256u64 * 1024 * 1024 + 1);
    rejects(v);
    let mut v = app();
    let second = v["files"][0].clone();
    v["files"].as_array_mut().unwrap().push(second);
    rejects(v);
    let mut v = app();
    v["files"] = json!([]);
    rejects(v);
    let mut v = app();
    v["format"] = json!(2);
    rejects(v);
}

#[test]
fn kind_is_app_or_absent() {
    // without a kind, app targets and the app component are not allowed
    let mut v = app();
    v.as_object_mut().unwrap().remove("kind");
    rejects(v);
    let mut v = good();
    v["files"][0]["component"] = json!("app");
    rejects(v);
    for bad in [json!("system"), json!(""), json!("APP"), json!(1)] {
        let mut v = good();
        v["kind"] = bad.clone();
        rejects(v);
        let mut v = app();
        v["kind"] = bad;
        rejects(v);
    }
}

fn drivers() -> Value {
    json!({"format":1,"kind":"drivers","version":"1.0.0","files":[
        {"name":"Net.kext.tar","target":"esp:anathema/drivers/Net.kext.tar","component":"kexts","sha256":"0".repeat(64),"size":10,
         "match":{"pci":[{"vendor":"10ec","device":"8125","subsystem":"1043:87d7"},{"vendor":"8086","device":"15f3"}],
                  "acpi":["PNP0C50"],"usb":[{"vendor":"0bda","product":"8153"}],
                  "cpu":{"vendor":"AuthenticAMD","features":["avx2"]}}}]})
}

fn accepts(v: &Value) -> Manifest {
    parse(&serde_json::to_vec(v).unwrap()).unwrap_or_else(|e| panic!("{e}: {v}"))
}

#[test]
fn a_drivers_manifest_parses() {
    assert_eq!(accepts(&drivers()).kind.as_deref(), Some("drivers"));
    for m in [
        json!({"pci":[{"vendor":"10ec","device":"8125"}]}),
        json!({"acpi":["PNP0C50"]}),
        json!({"usb":[{"vendor":"0bda","product":"8153"}]}),
        json!({"cpu":{"vendor":"AuthenticAMD"}}),
        json!({"cpu":{"features":["avx2","sse4.2"]}}),
    ] {
        let mut v = drivers();
        v["files"][0]["match"] = m;
        accepts(&v);
    }
}

#[test]
fn rejects_bad_driver_files() {
    for (field, bad) in [
        ("name", json!("Net.kext")),
        ("name", json!(".Net.kext.tar")),
        ("name", json!(".kext.tar")),
        ("name", json!("a b.kext.tar")),
        ("target", json!("esp:anathema/Net.kext.tar")),
        ("target", json!("esp:anathema/drivers/Other.kext.tar")),
        ("target", json!("esp:anathema/drivers/../Net.kext.tar")),
        ("target", json!("esp:EFI/BOOT/BOOTX64.EFI")),
        ("component", json!("other")),
        ("sha256", json!("abc")),
        ("size", json!(256u64 * 1024 * 1024 + 1)),
    ] {
        let mut v = drivers();
        v["files"][0][field] = bad;
        rejects(v);
    }
    let mut v = drivers();
    let mut second = v["files"][0].clone();
    second["name"] = json!("NET.kext.tar");
    second["target"] = json!("esp:anathema/drivers/NET.kext.tar");
    v["files"].as_array_mut().unwrap().push(second);
    rejects(v);
}

#[test]
fn rejects_bad_match_objects() {
    for bad in [
        json!(null),
        json!({}),
        json!([]),
        json!("pci"),
        json!({"sdio":["x"]}),
        json!({"pci":[{"vendor":"10ec","device":"8125"}],"extra":1}),
        json!({"pci":[]}),
        json!({"pci":{"vendor":"10ec","device":"8125"}}),
        json!({"pci":[{"vendor":"10ec"}]}),
        json!({"pci":[{"vendor":"10EC","device":"8125"}]}),
        json!({"pci":[{"vendor":"0x10ec","device":"8125"}]}),
        json!({"pci":[{"vendor":"10ec","device":"125"}]}),
        json!({"pci":[{"vendor":"10ec","device":"8125","subsystem":"1043"}]}),
        json!({"pci":[{"vendor":"10ec","device":"8125","subsystem":"1043:87D7"}]}),
        json!({"pci":[{"vendor":"10ec","device":"8125","class":"0200"}]}),
        json!({"pci":[["10ec","8125"]]}),
        json!({"acpi":[]}),
        json!({"acpi":[""]}),
        json!({"acpi":[1]}),
        json!({"acpi":["PNP 0C50"]}),
        json!({"usb":[{"vendor":"0bda"}]}),
        json!({"usb":[{"vendor":"0bda","device":"8153"}]}),
        json!({"cpu":{}}),
        json!({"cpu":{"vendor":""}}),
        json!({"cpu":{"features":[]}}),
        json!({"cpu":{"features":["AVX2"]}}),
        json!({"cpu":{"family":6}}),
        json!({"cpu":["AuthenticAMD"]}),
    ] {
        let mut v = drivers();
        v["files"][0]["match"] = bad;
        rejects(v);
    }
    let mut v = drivers();
    v["files"][0].as_object_mut().unwrap().remove("match");
    rejects(v);
}

#[test]
fn match_belongs_to_drivers_only() {
    let m = json!({"acpi":["PNP0C50"]});
    let mut v = good();
    v["files"][0]["match"] = m.clone();
    rejects(v);
    let mut v = app();
    v["files"][0]["match"] = m;
    rejects(v);
    // the drivers folder is not a system target
    let mut v = good();
    v["files"][0]["target"] = json!("esp:anathema/drivers/x.kext.tar");
    rejects(v);
}

#[test]
fn macos_build_is_shape_checked_and_only_for_system_updates() {
    let mac = json!({"version":"27.3","build":"26C62"});
    let mut v = good();
    v["macos"] = mac.clone();
    let m = accepts(&v);
    assert_eq!(m.macos.unwrap().build, "26C62");
    for (version, build) in [("27", "27D5105a"), ("27.3.1", "26C5056a")] {
        let mut v = good();
        v["macos"] = json!({"version":version,"build":build});
        accepts(&v);
    }
    for bad in [
        json!({}),
        json!("26C62"),
        json!({"version":"27.3"}),
        json!({"build":"26C62"}),
        json!({"version":"27.3","build":"26C62","url":"x"}),
        json!({"version":"","build":"26C62"}),
        json!({"version":"27.","build":"26C62"}),
        json!({"version":"27.3.1.1","build":"26C62"}),
        json!({"version":"v27","build":"26C62"}),
        json!({"version":"27.3","build":""}),
        json!({"version":"27.3","build":"26c62"}),
        json!({"version":"27.3","build":"26C"}),
        json!({"version":"27.3","build":"C62"}),
        json!({"version":"27.3","build":"26C62\n"}),
        json!({"version":"27.3","build":"26C62ab"}),
    ] {
        let mut v = good();
        v["macos"] = bad;
        rejects(v);
    }
    for mut v in [app(), drivers()] {
        v["macos"] = mac.clone();
        rejects(v);
    }
}

#[test]
fn the_installer_keys_are_optional_and_belong_to_drivers() {
    // an older drivers manifest has none of them
    let old = accepts(&drivers());
    assert_eq!(old.files[0].driver, DriverInfo::default());
    let mut v = drivers();
    let f = &mut v["files"][0];
    f["title"] = json!("Realtek 2.5 Gigabit Ethernet");
    f["tested"] = json!("vm");
    f["boot_args"] = json!(["anything=1"]); // the installer's engine holds the allowlist, not this reader
    f["a_later_key"] = json!(true);
    assert_eq!(accepts(&v).files[0].driver.title.as_deref(), Some("Realtek 2.5 Gigabit Ethernet"));
    for (key, bad) in [
        ("id", json!("has space")),
        ("title", json!("x".repeat(81))),
        ("description", json!("")),
        ("pci_class", json!(["0200", "02"])),
        ("needs", json!(["../x"])),
        ("conflicts", json!("com.apple.x")),
    ] {
        let mut v = drivers();
        v["files"][0][key] = bad.clone();
        assert!(parse(&serde_json::to_vec(&v).unwrap()).is_err(), "{key} {bad}");
    }
    let mut v = good();
    v["files"][0]["title"] = json!("no");
    assert!(parse(&serde_json::to_vec(&v).unwrap()).is_err());
}
