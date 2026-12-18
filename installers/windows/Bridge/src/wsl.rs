use crate::{app_data, emit, image, signed, system_binary};
use anyhow::{bail, ensure, Context, Result};
use serde_json::json;
use std::{
    env,
    fs::{self, File},
    os::windows::process::CommandExt,
    path::Path,
    process::{Command, Stdio},
};

const BUNDLE: &str = "anathema-beta1-linux-x86_64.tar.gz";
const SHA: &str = "e4d19a38227f7b8afb72d7b5ebb55e375c1920b231922179fa0a44a7aebad98f";

const AOT_H: &str = "abd6656be1f754aa2d4b5efa234ccbfcf5e9ada02a83faf135dda64843aa6761";

fn valid_username(user: &str) -> bool {
    (1..=31).contains(&user.len())
        && user.as_bytes()[0].is_ascii_alphabetic()
        && user.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
}

fn hex(value: &str, n: usize) -> bool {
    value.len() == n && value.bytes().all(|b| b.is_ascii_hexdigit())
}

#[cfg(test)]
fn invoke(
    script: &str,
    bundle: &Path,
    data: &Path,
    action: &str,
    token: &str,
    value: &str,
) -> Command {
    let core = signed::Core {
        bundle: bundle.to_owned(),
        sha256: SHA.into(),
        aot_h_sha256: AOT_H.into(),
    };
    invoke_core(script, &core, data, action, token, value)
}

fn invoke_core(
    script: &str,
    core: &signed::Core,
    data: &Path,
    action: &str,
    token: &str,
    value: &str,
) -> Command {
    let mut cmd = Command::new(system_binary("wsl.exe"));
    cmd.creation_flags(0x0800_0000)
        .args([
            "--cd",
            "~",
            "--exec",
            "/bin/bash",
            "--noprofile",
            "--norc",
            "-c",
        ])
        .arg(script.replace('\r', ""))
        .args(["anathema", action, token])
        .arg(&core.bundle)
        .arg(data)
        .args([&core.sha256, value, &core.aot_h_sha256]);
    if action != "build" {
        cmd.stdin(Stdio::null());
    }
    cmd
}

pub fn run(args: &[&str]) -> Result<i32> {
    let (action, token, value) = match args {
        ["probe"] => ("probe", "probe", "-"),
        [action @ ("cancel" | "license"), id] if hex(id, 32) => (*action, *id, "-"),
        ["fetch", id, sha] if hex(id, 32) && hex(sha, 64) => ("fetch", *id, *sha),
        ["build", id, user] if hex(id, 32) && valid_username(user) => ("build", *id, *user),
        _ => bail!("Invalid build session, account name or license digest"),
    };
    // ANATHEMA_CORE names a downloaded core release. Its manifest has to carry our signature.
    let core = match env::var_os("ANATHEMA_CORE") {
        Some(dir) if action != "cancel" => signed::core(Path::new(&dir))?,
        _ => signed::Core {
            bundle: env::current_exe()?.with_file_name(BUNDLE),
            sha256: SHA.into(),
            aot_h_sha256: AOT_H.into(),
        },
    };
    let data = app_data()?;
    if action != "cancel" {
        ensure!(
            core.bundle.is_file(),
            "The Linux bundle is missing. Reinstall Anathema."
        );
        fs::create_dir_all(data.join("out"))?;
    }
    let partial = data.join("out").join(format!("stick-{token}.partial"));
    let status = invoke_core(include_str!("wsl.sh"), &core, &data, action, token, value)
        .status()
        .context("Cannot launch WSL. Install and start a WSL 2 Linux distribution.")?;
    if !status.success() {
        if action == "build" {
            let _ = fs::remove_file(&partial);
        }
        return Ok(status.code().unwrap_or(1));
    }
    if action == "build" {
        let mut file = File::open(&partial).context("The core did not produce an image")?;
        let size = file.metadata()?.len();
        image::Layout::inspect(&mut file, size)?;
        emit(json!({"event":"step","id":"seal","title":"Checking the completed disk image"}));
        let digest = image::hash_file(&mut file, |n, t| {
            if n % (128 << 20) == 0 || n == t {
                emit(json!({"event":"progress","done":n,"total":t,"unit":"bytes"}));
            }
        })?;
        drop(file);
        fs::rename(&partial, data.join("out").join("stick.img"))
            .context("Cannot save the completed image")?;
        emit(json!({"event":"image","size":size,"digest":digest}));
        emit(json!({"event":"done"}));
    }
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::time::{SystemTime, UNIX_EPOCH};

    fn session() -> String {
        format!(
            "{:032x}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        )
    }

    // Integration tests must never lock or write to a user's real build or cache.
    fn test_init() -> String {
        let (init, _) = include_str!("wsl.sh")
            .split_once("case \"$action\" in")
            .unwrap();
        let script = init
            .replace(
                r#"root="$HOME/.local/share/anathema/windows""#,
                r#"root=$(mktemp -d /tmp/anathema-check.XXXXXXXX)"#,
            )
            .replace(
                r#"cache="$HOME/.cache/anathema""#,
                r#"cache="$stage/test-cache""#,
            )
            .replace(r#"rm -rf -- "$stage""#, r#"rm -rf -- "$root""#);
        assert!(!script.contains("$HOME/"));
        assert!(script.contains("root=$(mktemp -d /tmp/anathema-check."));
        script
    }

    #[test]
    #[ignore = "requires WSL 2 and the pinned archive in App, never uses a physical drive"]
    fn real_core_image_and_host_round_trip() -> Result<()> {
        let token = session();
        let bundle = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .join("App")
            .join(BUNDLE);
        let dir = env::temp_dir().join(format!("Anathema image test {token}"));
        fs::create_dir(&dir)?;
        let init = test_init();
        let script = format!(
            "{init}\n{}",
            r#"
mkdir -p "$stage/test/esp/EFI/BOOT" "$stage/test/esp/anathema"
cp "$assets/BOOTX64.EFI" "$stage/test/esp/EFI/BOOT/"
printf 'test only' > "$stage/test/esp/anathema/xargs.txt"
truncate -s 4MiB "$stage/test/apfs.img"
printf 'sentinel' | dd of="$stage/test/apfs.img" conv=notrunc status=none
image="image:$windows/test.img"
phase "$core" write-stick --disk "$image" --confirm "$image" --out "$stage/test"
"#
        );
        let result = invoke(&script, &bundle, &dir, "image-test", &token, "-").output()?;
        ensure!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        let events: Vec<serde_json::Value> = String::from_utf8(result.stdout)?
            .lines()
            .map(serde_json::from_str)
            .collect::<std::result::Result<_, _>>()?;
        assert!(events.iter().any(|e| e["event"] == "next"));
        assert_eq!(events.last().unwrap()["event"], "done");
        let size = 256 << 20;
        let mut src = File::open(dir.join("test.img"))?;
        let mut dst = File::options()
            .create_new(true)
            .read(true)
            .write(true)
            .open(dir.join("target.img"))?;
        dst.set_len(size)?;
        let layout = image::Layout::inspect(&mut src, size)?;
        layout.install(&mut src, &mut dst, |_, _, _| {})?;
        image::Layout::inspect(&mut dst, size)?;
        use std::io::{Seek, SeekFrom};
        dst.seek(SeekFrom::Start(201 << 20))?;
        let mut payload = [0u8; 8];
        dst.read_exact(&mut payload)?;
        assert_eq!(&payload, b"sentinel");
        drop((src, dst));
        fs::remove_dir_all(dir)?;
        Ok(())
    }

    #[test]
    #[ignore = "requires WSL 2, Clang, ld64.lld and the pinned archive in App"]
    fn translate_sample_with_bundled_header() -> Result<()> {
        let token = session();
        let bundle = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .join("App")
            .join(BUNDLE);
        let dir = env::temp_dir().join(format!("Anathema compiler test {token}"));
        fs::create_dir(&dir)?;
        let init = test_init();
        let script = format!(
            "{init}\n{}",
            r#"
cd "$stage"
linker="/usr/lib/llvm-$version/bin/ld64.lld"
[[ -x $linker ]] || linker=$(command -v ld64.lld || command -v "ld64.lld-$version")
printf '%s\n' 'int main(void) { return 0; }' | "$M27AOT_CC" -target arm64-apple-macos14.0 -nostdlib -x c -c - -o sample.o
"$linker" -arch arm64 -platform_version macos 14.0 14.0 -e _main -o sample sample.o
phase "$assets/m27aot" sample -o output.x86 --work tmp --jobs 1 --portable --rt-objs "$assets/rt"
grep -Fq '#include "aot.h"' tmp/*.c
file output.x86 | grep -q 'Mach-O 64-bit x86_64'
"#
        );
        let result = invoke(&script, &bundle, &dir, "build", &token, "Tester")
            .stdin(Stdio::null())
            .output()?;
        fs::remove_dir_all(dir)?;
        ensure!(
            result.status.success(),
            "Sample translation failed: {}",
            String::from_utf8_lossy(&result.stderr)
        );
        Ok(())
    }

    #[test]
    #[ignore = "requires WSL 2 and the pinned archive in App, no Apple download"]
    fn verifies_runtime_and_passes_secret_only_on_stdin() -> Result<()> {
        let token = session();
        let bundle = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .join("App")
            .join(BUNDLE);
        let dir = env::temp_dir().join(format!("Anathema runtime test {token}"));
        fs::create_dir(&dir)?;
        let init = test_init();
        let script = format!(
            "{init}\n{}",
            r#"
printf 'synthetic invalid package' >"$stage/fake.pkg"
phase "$core" build --out "$stage/build" --assets "$assets" --cache "$cache" --source "$stage/fake.pkg" --user Tester --password-stdin
"#
        );
        let mut child = invoke(&script, &bundle, &dir, "build", &token, "Tester")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        let sample = session();
        writeln!(child.stdin.take().unwrap(), "{sample}")?;
        let result = child.wait_with_output()?;
        let stdout = String::from_utf8_lossy(&result.stdout);
        assert!(!result.status.success());
        assert!(
            !stdout.contains(&sample) && !String::from_utf8_lossy(&result.stderr).contains(&sample)
        );
        assert!(
            stdout.contains("runtime objects: macOS build") && stdout.contains("\"extract\""),
            "{stdout}\n{}",
            String::from_utf8_lossy(&result.stderr)
        );
        fs::remove_dir_all(dir)?;
        Ok(())
    }
    #[test]
    fn forbids_shell_input_and_unknown_actions() {
        for user in [
            "",
            "1test",
            "_root",
            "a b",
            "a\nb",
            "a;rm",
            "a/b",
            "José",
            &"a".repeat(32),
        ] {
            assert!(!valid_username(user));
        }
        assert!(valid_username("Rift_27"));
        assert!(run(&["write-image", "disk0"]).is_err());
        assert!(run(&["fetch", "../", "x"]).is_err());
        assert!(run(&["build", &"b".repeat(32), "a && b"]).is_err());
    }
}
