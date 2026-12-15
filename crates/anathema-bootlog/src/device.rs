//! Resolve the single APFS store hosting /, never the first removable disk.
use anathema_bootlog::PARTITION_SIZE;
use serde_json::Value;

const TYPE: &str = "6E766C6F-672D-616E-6174-68656D613031";

fn store(stores: &Value) -> Option<(&str, &str)> {
    let [entry] = stores.as_array()?.as_slice() else {
        return None;
    };
    let id = entry["APFSPhysicalStore"].as_str()?;
    let (disk, part) = id.rsplit_once('s')?;
    let number = disk.strip_prefix("disk")?;
    if number.is_empty()
        || !number
            .bytes()
            .chain(part.bytes())
            .all(|b| b.is_ascii_digit())
        || part.parse::<u32>().ok()? == 0
    {
        return None;
    }
    Some((disk, id))
}

fn select(stores: &Value, partitions: &Value) -> Option<String> {
    let (disk, root) = store(stores)?;
    let parts = partitions.as_array()?;
    if !parts
        .iter()
        .any(|p| p["DeviceIdentifier"] == root && p["Content"] == "Apple_APFS")
    {
        return None;
    }
    let mut logs = parts.iter().filter(|p| {
        p["Content"]
            .as_str()
            .is_some_and(|s| s.eq_ignore_ascii_case(TYPE))
    });
    let log = logs.next()?;
    let id = log["DeviceIdentifier"].as_str()?;
    let suffix = id.strip_prefix(disk)?.strip_prefix('s')?;
    if logs.next().is_some()
        || log["Size"] != PARTITION_SIZE
        || id == root
        || !suffix.bytes().all(|c| c.is_ascii_digit())
        || suffix.parse::<u32>().ok()? == 0
    {
        return None;
    }
    Some(id.to_owned())
}

#[cfg(target_os = "macos")]
pub fn open() -> std::io::Result<std::fs::File> {
    use std::io::{Error, Write};
    use std::process::{Command, Stdio};

    fn plist(action: &str, disk: &str) -> std::io::Result<Vec<u8>> {
        let out = Command::new("/usr/sbin/diskutil")
            .args([action, "-plist", disk])
            .output()?;
        if !out.status.success() {
            return Err(Error::other("diskutil failed"));
        }
        Ok(out.stdout)
    }
    fn get(xml: &[u8], key: &str, format: &str) -> std::io::Result<String> {
        let mut child = Command::new("/usr/bin/plutil")
            .args(["-extract", key, format, "-o", "-", "-"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        child.stdin.take().unwrap().write_all(xml)?;
        let out = child.wait_with_output()?;
        if !out.status.success() {
            return Err(Error::other("missing disk metadata"));
        }
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
    }
    fn resolve() -> std::io::Result<String> {
        let stores =
            serde_json::from_str(&get(&plist("info", "/")?, "APFSPhysicalStores", "json")?)?;
        let (disk, _) =
            store(&stores).ok_or_else(|| Error::other("expected one physical store"))?;
        let info = plist("info", disk)?;
        if get(&info, "BusProtocol", "raw")? != "USB"
            || get(&info, "Internal", "raw")? != "false"
            || get(&info, "WholeDisk", "raw")? != "true"
            || get(&info, "DeviceIdentifier", "raw")? != disk
        {
            return Err(Error::other("root is not on external USB"));
        }
        let parts = serde_json::from_str(&get(
            &plist("list", disk)?,
            "AllDisksAndPartitions.0.Partitions",
            "json",
        )?)?;
        select(&stores, &parts).ok_or_else(|| Error::other("no unique bootlog partition"))
    }
    let id = resolve()?;
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(format!("/dev/{id}"))?;
    if resolve()? != id {
        return Err(Error::other("disk changed during discovery"));
    }
    Ok(file)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_one_exact_sibling_of_the_root_store() {
        let stores = json!([{"APFSPhysicalStore":"disk12s2"}]);
        let mut parts = json!([
            {"DeviceIdentifier":"disk12s2", "Content":"Apple_APFS"},
            {"DeviceIdentifier":"disk12s3", "Content":TYPE, "Size":PARTITION_SIZE}
        ]);
        assert_eq!(select(&stores, &parts).as_deref(), Some("disk12s3"));
        let mut many = stores.clone();
        many.as_array_mut().unwrap().push(stores[0].clone());
        assert!(select(&many, &parts).is_none());
        for (field, value) in [
            ("Size", json!(1024)),
            ("Content", json!("EFI")),
            ("DeviceIdentifier", json!("disk2s3")),
            ("DeviceIdentifier", json!("disk12s2")),
        ] {
            let mut wrong = parts.clone();
            wrong[1][field] = value;
            assert!(select(&stores, &wrong).is_none());
        }
        let duplicate = parts[1].clone();
        parts.as_array_mut().unwrap().push(duplicate);
        assert!(select(&stores, &parts).is_none());
    }
}
