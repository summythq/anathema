//! What `room` asks Windows, through the storage cmdlets of PowerShell (`MSFT_Disk`, `MSFT_Partition`, `MSFT_Volume`:
//! what Disk Management works with). Every answer comes back as JSON, never as text meant for people. The one change
//! made is `Resize-Partition`, and Windows does all of it. The partition table is only read.

use crate::disks;
use crate::identity;
use crate::platform;
use crate::room::{self, Drive, Env, Facts, Limits, Part, Sleep, Table, Volume};
use serde_json::Value;
use std::io::{Read, Seek, SeekFrom};
use std::process::Stdio;
use std::time::Duration;

/// Asking how small a partition can get reads much of the volume on a slow disk.
const ASK_WITHIN: Duration = Duration::from_secs(600);

fn script(body: &str) -> String {
    format!("$ErrorActionPreference='Stop'; $ProgressPreference='SilentlyContinue'; [Console]::OutputEncoding=[Text.Encoding]::UTF8; {body}")
}

fn ask(body: &str) -> Result<String, String> {
    let out = disks::answer_of(platform::powershell(&script(body)), "PowerShell", ASK_WITHIN)?;
    Ok(String::from_utf8_lossy(&out).trim().trim_start_matches('\u{feff}').to_string())
}

/// As `ask`, without a time limit: a step that changes or checks a volume must never be stopped half way.
fn wait(body: &str) -> Result<String, String> {
    let o = platform::powershell(&script(body)).stdin(Stdio::null()).output().map_err(|e| format!("running PowerShell: {e}"))?;
    if !o.status.success() {
        return Err(String::from_utf8_lossy(&o.stderr).trim().to_string());
    }
    Ok(String::from_utf8_lossy(&o.stdout).trim().to_string())
}

/// The drives Windows is on (`only`: these disk numbers instead, for the tests).
pub fn facts(only: Option<&[u32]>) -> Result<Facts, String> {
    let which = match only {
        Some(n) => format!("@({}) -contains [int]$_.Number", n.iter().map(u32::to_string).collect::<Vec<_>>().join(",")),
        None => "$_.IsSystem -or $_.IsBoot".into(),
    };
    let body = format!(
        "$shell = New-Object -ComObject Shell.Application; \
         $drives = @(Get-Disk | Where-Object {{ {which} }} | ForEach-Object {{ $d = $_; \
           $parts = @(Get-Partition -DiskNumber $d.Number -ErrorAction SilentlyContinue | ForEach-Object {{ $p = $_; \
             $letter = ([string]$p.DriveLetter).Trim([char]0); $vol = $null; $min = $null; $why = ''; $lock = -1; \
             if ($letter) {{ \
               try {{ $v = Get-Volume -Partition $p; $vol = [pscustomobject]@{{ fs = [string]$v.FileSystem; label = [string]$v.FileSystemLabel; free = $v.SizeRemaining; \
                      healthy = ([string]$v.HealthStatus -eq 'Healthy' -and (@($v.OperationalStatus) -join ',') -eq 'OK'); \
                      status = ([string]$v.HealthStatus + ' ' + (@($v.OperationalStatus) -join ',')) }} }} catch {{ $why = [string]$_ }} \
               try {{ $said = $shell.NameSpace($letter + ':\\').Self.ExtendedProperty('System.Volume.BitLockerProtection'); if ($null -ne $said -and [string]$said -ne '') {{ $lock = [int]$said }} }} catch {{ }} \
               try {{ $min = (Get-PartitionSupportedSize -DiskNumber $p.DiskNumber -PartitionNumber $p.PartitionNumber).SizeMin }} catch {{ $why = [string]$_ }} \
             }} \
             [pscustomobject]@{{ n = $p.PartitionNumber; guid = [string]$p.Guid; offset = $p.Offset; size = $p.Size; type = [string]$p.GptType; letter = $letter; boot = [bool]$p.IsBoot; vol = $vol; min = $min; lock = $lock; why = $why }} \
           }}); \
           [pscustomobject]@{{ n = $d.Number; path = $d.Path; model = $d.FriendlyName; guid = [string]$d.Guid; size = $d.Size; sector = $d.LogicalSectorSize; bus = [string]$d.BusType; style = [string]$d.PartitionStyle; windows = [bool]($d.IsSystem -or $d.IsBoot); serial = ([string]$d.SerialNumber).Trim(); readonly = [bool]$d.IsReadOnly; parts = $parts }} \
         }}); \
         $pending = (Test-Path 'HKLM:\\SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\WindowsUpdate\\Auto Update\\RebootRequired') -or (Test-Path 'HKLM:\\SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Component Based Servicing\\RebootPending'); \
         $others = @(); $told = $true; \
         try {{ $others = @(Get-Volume | Where-Object {{ [string]$_.DriveType -eq 'Fixed' -and ([string]$_.FileSystem -eq 'NTFS' -or (-not $_.FileSystem -and $_.DriveLetter)) -and ([string]$_.DriveLetter + ':') -ne $env:SystemDrive }} | ForEach-Object {{ [pscustomobject]@{{ path = [string]$_.Path; fs = [string]$_.FileSystem }} }}) }} catch {{ $told = $false }} \
         ConvertTo-Json -Depth 6 -Compress -InputObject ([pscustomobject]@{{ pending = $pending; drives = $drives; others = $others; told = $told }})"
    );
    let raw = ask(&body)?;
    let v: Value = serde_json::from_str(&raw).map_err(|e| format!("reading the drives from PowerShell: {e}"))?;
    let list = |v: &Value| match v {
        Value::Array(a) => a.clone(),
        o @ Value::Object(_) => vec![o.clone()],
        _ => vec![],
    };
    let text = |v: &Value| v.as_str().unwrap_or_default().to_string();
    let id = |v: &Value| v.as_str().unwrap_or_default().trim_matches(['{', '}']).to_ascii_lowercase();
    let drives = list(&v["drives"])
        .iter()
        .map(|d| {
            Ok(Drive {
                number: d["n"].as_u64().ok_or("a disk without a number")? as u32,
                path: text(&d["path"]),
                model: text(&d["model"]),
                guid: id(&d["guid"]),
                size: d["size"].as_u64().unwrap_or(0),
                sector: d["sector"].as_u64().unwrap_or(0),
                bus: text(&d["bus"]).to_ascii_lowercase(),
                style: text(&d["style"]).to_ascii_uppercase(),
                windows: d["windows"].as_bool().unwrap_or(false),
                serial: text(&d["serial"]),
                external: identity::comes_out(&text(&d["path"])).unwrap_or(true),
                read_only: d["readonly"].as_bool().unwrap_or(true),
                parts: list(&d["parts"])
                    .iter()
                    .map(|p| Part {
                        number: p["n"].as_u64().unwrap_or(0) as u32,
                        guid: id(&p["guid"]),
                        offset: p["offset"].as_u64().unwrap_or(0),
                        size: p["size"].as_u64().unwrap_or(0),
                        kind: id(&p["type"]),
                        letter: text(&p["letter"]),
                        boot: p["boot"].as_bool().unwrap_or(false),
                        volume: p["vol"].is_object().then(|| Volume {
                            fs: text(&p["vol"]["fs"]),
                            label: text(&p["vol"]["label"]),
                            free: p["vol"]["free"].as_u64().unwrap_or(0),
                            healthy: p["vol"]["healthy"].as_bool().unwrap_or(false),
                        }),
                        bitlocker: p["lock"].as_u64().filter(|&n| n <= 6).map_or(room::BITLOCKER_UNKNOWN, |n| n as u32),
                        min: p["min"].as_u64().filter(|&m| m > 0),
                        error: text(&p["why"]),
                    })
                    .collect(),
            })
        })
        .collect::<Result<Vec<_>, String>>()?;
    // every other volume a Windows could be on; one that is locked, or a list Windows would not give, can't be told
    let unknown = if v["told"].as_bool() == Some(true) { Sleep::None } else { Sleep::Unknown };
    let other = list(&v["others"])
        .iter()
        .map(|o| if text(&o["fs"]).is_empty() { Sleep::Unknown } else { room::hibernated(&text(&o["path"])) })
        .fold(unknown, Sleep::max);
    Ok(Facts { drives, restart_pending: v["pending"].as_bool().unwrap_or(true), on_battery: on_battery(), elevated: platform::is_elevated(), other })
}

fn on_battery() -> bool {
    use windows_sys::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
    let mut s: SYSTEM_POWER_STATUS = unsafe { std::mem::zeroed() };
    // 0 is off line; 255, not known, is what some desktops say
    (unsafe { GetSystemPowerStatus(&mut s) }) != 0 && s.ACLineStatus == 0
}

/// PowerShell that leaves `$p` as the partition described, and stops when it is not there as it was.
fn pick(d: &Drive, p: &Part) -> Result<String, String> {
    let guid = |g: &str| if g.len() == 36 && g.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-') { Ok(format!("{{{g}}}")) } else { Err(format!("not an id: {g:?}")) };
    Ok(format!(
        "$p = @(Get-Partition -DiskNumber {n} | Where-Object {{ $_.Guid -eq '{part}' }}); \
         if ($p.Count -ne 1 -or $p[0].Offset -ne {offset} -or $p[0].Size -ne {size} -or (Get-Disk -Number {n}).Guid -ne '{disk}') {{ throw 'the partition is not the one that was checked' }}; $p = $p[0]; ",
        n = d.number,
        part = guid(&p.guid)?,
        disk = guid(&d.guid)?,
        offset = p.offset,
        size = p.size,
    ))
}

/// `Repair-Volume -Scan`: Windows' own check, which changes nothing.
pub fn check(d: &Drive, p: &Part) -> Result<bool, String> {
    let said = wait(&format!("{}[string](Get-Volume -Partition $p | Repair-Volume -Scan)", pick(d, p)?))?;
    match said.as_str() {
        "NoErrorsFound" => Ok(true),
        "" => Err("Windows' check said nothing".into()),
        _ => Ok(false),
    }
}

pub fn resize(d: &Drive, p: &Part, size: u64) -> Result<(), String> {
    wait(&format!("{}Resize-Partition -InputObject $p -Size {size}", pick(d, p)?)).map(drop)
}

/// The first sectors of the drive and the entries of its table, read only.
pub fn table(d: &Drive) -> Result<Table, String> {
    let sector = d.sector;
    if sector != 512 {
        return Err(format!("sectors of {sector} bytes"));
    }
    let io = |e: std::io::Error| format!("reading the partition table: {e}");
    let mut f = std::fs::File::open(&d.path).map_err(io)?;
    let mut read = |at: u64, len: u64| -> Result<Vec<u8>, String> {
        let mut buf = vec![0; len as usize];
        f.seek(SeekFrom::Start(at)).map_err(io)?;
        f.read_exact(&mut buf).map_err(io)?;
        Ok(buf)
    };
    let mbr = read(0, sector)?;
    let header = read(sector, sector)?;
    let n = |r: std::ops::Range<usize>| header[r].iter().rev().fold(0u64, |n, &b| n << 8 | u64::from(b));
    let (lba, count, size) = (n(72..80), n(80..84), n(84..88));
    if &header[..8] != b"EFI PART" || count == 0 || count > 4096 || !(128..=4096).contains(&size) || lba < 2 || lba > 1 << 20 {
        return Err("no GPT table that can be read".into());
    }
    let entries = read(lba * sector, (count * size).div_ceil(sector) * sector)?;
    Ok(Table { mbr, header, entries })
}

/// The program's own `room::Env`.
pub fn with_system<R>(run: impl FnOnce(&Env) -> R) -> R {
    let look = || facts(None);
    run(&Env { facts: &look, check: &check, resize: &resize, table: &table, limits: Limits::default() })
}
