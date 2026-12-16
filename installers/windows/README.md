# Anathema for Windows

This is the WinUI 3 installer for the macOS 27.3 (26C62) release. The release is one unsigned, self-contained x64 executable. It does not include macOS. Open **Anathema.exe** to start the nine-step guide. **Preview desktop** opens the dark welcome view with desktop and lock-screen screenshots. **USB drives** scans devices without writing anything.

## Before starting

- Use x64 Windows with WSL 2 and a default Linux distribution that has Bash, util-linux, tar, gzip, coreutils and Clang 17 or later. Launch the distribution once to complete setup.
- A fresh build needs roughly 62 GB free for the Linux workspace and 31 GB free for the Windows image. If both sit on the same physical drive, allow room for both. Anathema checks the host drive backing the WSL virtual disk when Windows reports its location.
- Back up the target USB first. Use a removable drive sold as 32 GB or larger. The actual finished image must fit. Fixed, protected, system and ambiguous disks are rejected.
- Hardware support varies. Use **Known limitations** before building and keep personal data off this test system.

## Native core bundle

When `anathema-beta1-windows-x86_64.tar.gz` sits next to the exe, the helper runs the core directly on Windows with its bundled Clang. WSL is not needed and the WSL requirement above does not apply. The bundle is unpacked once into `%LOCALAPPDATA%\Anathema\core\<sha>`. The package cache is `%LOCALAPPDATA%\Anathema\cache`, build checkpoints are in `work` and the image is `out\stick.img`. A fresh build needs about 62 GB plus 31 GB free on the profile drive. Set `ANATHEMA_WSL=1` to use the Linux bundle in WSL instead. Without the Windows bundle the helper falls back to WSL as before.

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

`-Bundle` still takes the Linux archive for the WSL fallback. Either one is enough, and the build copies each into `App` after checking its SHA-256 against `SHA` in `Bridge\src\wsl.rs` or `NATIVE_SHA` in `Bridge\src\native.rs`.

The build pins the team-built Linux bundle (core with the AMD loader and volume root fixes, portable m27aot, the macOS 27.3 final (26C62) runtime and its matching `aot.h`). Its SHA-256 is `6c8b205eaaf4c2f4bae3b917a7ea67d71091a0a5098ec392b4ff770077b4ccdd`. The bridge checks the archive, runtime manifest and header, then asks Clang to compile a minimal include before the package download.

- Run `.\build.ps1 -Test` for local Rust and .NET tests once the archive is in `App`. Supply `-Dotnet` to select a particular SDK launcher.
- Run `.\build.ps1 -Live` to add WSL integration, native hardware and USB scans, and a live license preview. The compiler fixture needs `ld64.lld` and `file` in Linux. It translates a tiny generated arm64 executable, tests a malformed package, and verifies a synthetic disk image in regular files. It never accepts terms, downloads the OS or writes a physical device.
- Both builds run a packaged startup check before publishing `dist\Anathema.exe` and `dist\Anathema.exe.sha256`. The EXE also accepts `--self-test` for local checks and `--self-test-wsl` for hardware, USB enumeration and compiler preflight. Both exit with code 0 on success.

Passing these checks does not establish that a full installation or hardware boot succeeds.
