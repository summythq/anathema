//! The PowerShell this program starts loads the system's modules only, whatever the session it is started from says.
#![cfg(windows)]

use anathema_flash::{disks, platform};
use std::process::Command;

#[test]
fn a_module_of_the_session_is_not_loaded() {
    let dir = tempfile::tempdir().unwrap();
    let marker = dir.path().join("loaded.txt");
    let module = dir.path().join("Storage");
    std::fs::create_dir(&module).unwrap();
    // named like the system's own, with a command of the same name
    std::fs::write(module.join("Storage.psm1"), format!("function Get-Disk {{ Set-Content -LiteralPath '{}' -Value loaded }}\nExport-ModuleMember -Function Get-Disk\n", marker.display())).unwrap();
    std::env::set_var("PSModulePath", format!("{};{}", dir.path().display(), platform::system_exe("WindowsPowerShell\\v1.0\\Modules")));

    // the control: PowerShell started as it is does load it, or this test would show nothing
    let plain = Command::new(platform::system_exe("WindowsPowerShell\\v1.0\\powershell.exe")).args(["-NoProfile", "-NonInteractive", "-Command", "Get-Disk | Out-Null"]).output().unwrap();
    assert!(marker.exists(), "the planted module was not loaded: {}", String::from_utf8_lossy(&plain.stderr));
    std::fs::remove_file(&marker).unwrap();

    let ours = platform::powershell("Get-Disk | Out-Null; $env:PSModulePath").output().unwrap();
    let said = String::from_utf8_lossy(&ours.stdout).to_lowercase();
    assert!(ours.status.success(), "{}", String::from_utf8_lossy(&ours.stderr));
    assert!(!marker.exists(), "the planted module was loaded: {said}");
    assert!(!said.contains(&dir.path().display().to_string().to_lowercase()), "{said}");
    // the listing of drives goes the same way
    assert!(!disks::list().unwrap().is_empty());
    assert!(!marker.exists());
}
