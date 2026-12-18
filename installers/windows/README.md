# Anathema for Windows

This is the WinUI 3 installer for the macOS 27.3 (26C62) release. The release is one unsigned, self-contained x64 executable. It does not include macOS. Open **Anathema.exe** to start the nine-step guide. **Preview desktop** opens the dark welcome view with desktop and lock-screen screenshots. **USB drives** scans devices without writing anything.

## Before starting

- Use x64 Windows 10 or 11. The installer runs the core natively and needs no WSL. Only with `ANATHEMA_WSL=1` does it use WSL 2 and a default Linux distribution that has Bash, util-linux, tar, gzip and coreutils (launch the distribution once to complete setup).
- A fresh build needs roughly 62 GB free for the Linux workspace and 31 GB free for the Windows image. If both sit on the same physical drive, allow room for both. Anathema checks the host drive backing the WSL virtual disk when Windows reports its location.
- Back up the target USB first. Use a removable drive sold as 32 GB or larger. The actual finished image must fit. Fixed, protected, system and ambiguous disks are rejected.
- Hardware support varies. Use **Known limitations** before building and keep personal data off this test system.

## Native core bundle

The helper runs the core directly on Windows with its bundled Clang. `anathema-beta1-windows-x86_64.tar.gz` is packaged inside the exe's folder and must match `NATIVE_SHA`. A missing or mismatched bundle stops the installer with an error that says so. It never falls back to WSL by itself. The bundle is unpacked once into `%LOCALAPPDATA%\Anathema\core\<sha>`. The package cache is `%LOCALAPPDATA%\Anathema\cache`, build checkpoints are in `work` and the image is `out\stick.img`. A fresh build needs about 62 GB plus 31 GB free on the profile drive. Set `ANATHEMA_WSL=1` to use the Linux bundle in WSL instead. That path is opt-in and needs the Linux bundle in the package.

## How the installer works

1. Check the host and the WSL tools. Apple’s terms are retrieved for review in a temporary directory. The app requires an explicit **Agree** before it offers to download.
2. Choose a local account for the test installation. The password is passed to the core on standard input. Set a unique password and keep the cached image private.
3. Select **Download & build**. The installer rechecks the license digest, retrieves macOS from Apple, checks the cached package, builds in Linux and validates the completed disk image on Windows. Cancelling here preserves reusable work. Only one build may own the WSL workspace.
4. Pick a USB, acknowledge the backup and type the exact displayed model. Windows asks for administrator permission for the write. After rechecking the device, the helper writes the image, relocates the backup GPT on larger media and verifies the written bytes. Do not unplug it until verification finishes.

The Linux package cache is at `~/.cache/anathema`. Build checkpoints and logs live under `~/.local/share/anathema/windows/out`. The Windows image is at `%LOCALAPPDATA%\Anathema\out\stick.img`. Do not upload these files with a bug report.

## Building from source

Use Windows PowerShell with the .NET 10 SDK, Windows SDK, Visual Studio C++ build tools and Rust for x86_64-pc-windows-msvc. Provide the team-built Linux archive as a local input. It and generated executables stay out of Git.

```powershell
.\build.ps1 -NativeBundle 'D:\builds\anathema-beta1-windows-x86_64.tar.gz' -Test
```

`-NativeBundle` is the Windows archive the installer runs and is required for a release build. `-Bundle` takes the Linux archive, which is only for the opt-in WSL path (`ANATHEMA_WSL=1`) and is optional. The build copies each into `App` after checking its SHA-256 against `NATIVE_SHA` in `Bridge\src\native.rs` or `SHA` in `Bridge\src\wsl.rs`.

The WSL path pins the team-built Linux bundle v6.3, v6 plus #310, #316 and #318 (Ethernet) (core with the AMD loader and volume root fixes, portable m27aot with the Cranelift backend, the macOS 27.3 final (26C62) runtime and its matching `aot.h`). Its SHA-256 is `e4d19a38227f7b8afb72d7b5ebb55e375c1920b231922179fa0a44a7aebad98f`. The bridge checks the archive, runtime manifest and header before the package download. The Windows bundle is made from the same Linux bundle by `tools/m27/windows-bundle.py`, and `NATIVE_SHA` and `AOT_H_SHA` in `native.rs` pin it and its `aot.h`.

- Run `.\build.ps1 -Test` for local Rust and .NET tests once the archive is in `App`. Supply `-Dotnet` to select a particular SDK launcher.
- Run `.\build.ps1 -Live` to add WSL integration, native hardware and USB scans, and a live license preview. It tests a malformed package and verifies a synthetic disk image in regular files. It never accepts terms, downloads the OS or writes a physical device.
- Both builds run a packaged startup check before publishing `dist\Anathema.exe` and `dist\Anathema.exe.sha256`. The EXE also accepts `--self-test` for local checks and `--self-test-wsl` for hardware, USB enumeration and WSL preflight. Both exit with code 0 on success.

Passing these checks does not establish that a full installation or hardware boot succeeds.

## Releases the installer reads

Both manifests are signed like system updates: `<file>.sig` is base64 of the raw Ed25519 signature over the exact file
bytes (`openssl pkeyutl -sign -rawin`, the key in `tools/release/system-update.sh`). Unsigned or badly signed
manifests are ignored.

- `installer-vX.Y.Z`: `installer-manifest.json` = `{"installer","core","assets","notes"}`, plus `SHA256SUMS` and
  `SHA256SUMS.sig`; the update download must match its line there.
- `core-vX.Y.Z`: `core-manifest.json` = `{"format":1,"version":"X.Y.Z","macos":"26C62","notes":"","bundles":{"linux-x86_64":{"name","sha256","size","aot_h_sha256"}}}`.
