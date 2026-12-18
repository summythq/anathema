#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod disks;
mod hardware;
mod image;
mod native;
mod signed;
mod wsl;

use anyhow::{bail, ensure, Context, Result};
use serde::de::DeserializeOwned;
use serde_json::{json, Value};
use std::{env, os::windows::process::CommandExt, path::PathBuf, process::Command};

fn system_binary(name: &str) -> PathBuf {
    PathBuf::from(env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into()))
        .join("System32")
        .join(name)
}

fn app_data() -> Result<PathBuf> {
    Ok(
        PathBuf::from(env::var_os("LOCALAPPDATA").context("No local app data folder")?)
            .join("Anathema"),
    )
}

fn powershell<T: DeserializeOwned>(script: &str) -> Result<T> {
    let output = Command::new(system_binary(r"WindowsPowerShell\v1.0\powershell.exe"))
        .args(["-NoLogo", "-NonInteractive", "-NoProfile", "-Command"])
        // The writer is elevated: never auto-load a module from the user's Documents folder.
        .arg(format!("$env:PSModulePath=[Environment]::SystemDirectory+'\\WindowsPowerShell\\v1.0\\Modules'; $ErrorActionPreference='Stop'; [Console]::OutputEncoding=[Text.UTF8Encoding]::new($false);\n{script}"))
        .creation_flags(0x0800_0000).output().context("Could not start Windows PowerShell")?;
    ensure!(
        output.status.success(),
        "Windows could not read the hardware. {}",
        String::from_utf8_lossy(&output.stderr)
            .lines()
            .next()
            .unwrap_or("Try again.")
    );
    serde_json::from_slice(&output.stdout).context("Windows returned incomplete hardware data")
}

fn emit(event: Value) {
    println!("{event}");
}

fn run() -> Result<i32> {
    let args: Vec<String> = env::args().skip(1).collect();
    let fields: Vec<&str> = args.iter().map(String::as_str).collect();
    match fields.as_slice() {
        ["limits"] => {
            for item in anathema_hwdb::Limits::embedded().limits {
                emit(json!({"event":"limitation","text":item.text,"detail":item.detail}));
            }
        }
        ["check"] => hardware::check()?,
        ["disks"] => disks::list()?,
        ["verify", path] => {
            if let Err(e) = signed::read(std::path::Path::new(path)) {
                emit(json!({"event":"error","code":"signature","text":format!("{e:#}"),"hint":""}));
                return Ok(1);
            }
        }
        ["write", session] => return disks::write(session).map(|_| 0),
        ["probe" | "license" | "fetch" | "build" | "cancel", ..] => {
            // The Windows core is the default. WSL only when ANATHEMA_WSL=1 asks for it.
            return if native::wsl_requested() {
                wsl::run(&fields)
            } else {
                native::run(&fields)
            };
        }
        _ => bail!("Expected check, limits, disks, probe, license, fetch, build or cancel"),
    }
    emit(json!({"event":"done"}));
    Ok(0)
}

fn main() {
    match run() {
        Ok(code) => std::process::exit(code),
        Err(e) => {
            // A missing or altered bundle is the app's own packaging problem, not a stopped build.
            let code = if e.downcast_ref::<native::BundleError>().is_some() {
                "assets"
            } else {
                "windows"
            };
            emit(json!({"event":"error","code":code,"text":format!("{e:#}"),"hint":""}));
            std::process::exit(1);
        }
    }
}
