# Anathema USB installer for Windows

A WinUI 3 app (Windows App SDK, C#, .NET 8) that puts the Anathema online installer (a live image of about 150 MB) on a
USB drive. It follows `apps/shared/FLASHER.md` for behaviour and `apps/shared/DESIGN.md` for looks and words. x64 only,
unpackaged and self-contained: no MSIX, no Store, no certificate. Unzip and run `Anathema.exe`.

The app does no downloading, checking or writing itself. It runs `anathema-flash.exe` (`crates/anathema-flash`) as a
child process and shows its events: `fetch`, `disks`, and `write`, the only step run with administrator rights
(`cmd.exe` through `ShellExecute` with `runas`, output followed through a file in a private folder under `%TEMP%`).

The Choose drive screen has "Also put macOS on this drive", off by default and shown only when
`anathema-flash.exe macos-info` says the copy is available. The copy is downloaded (`fetch --macos`) when a drive is
chosen with the box ticked, and passed to `write` as `--macos PATH`.

After the drive is written the app offers "Make room for macOS" (skipped in auto mode), and the first screen has a
link to it for someone who has the drive already. `anathema-flash room list
--json` sends one `room` event per Windows volume (what Windows can give, or why it can't be done) and `room make`
(administrator) has Windows make that partition smaller through its storage cmdlets, then reads the partition table
back: only that partition's end may differ. The rules are in `crates/anathema-flash/src/room.rs`, and how much macOS
needs is read at build time from the installer (`tools/m27/gui/installer/src/model.rs`).

The helper is found next to `Anathema.exe`, then at the path in `ANATHEMA_FLASH`.

## Layout

    App/    WinUI 3 window (thin XAML over the controller), assembly name Anathema
    Kit/    all the logic, no UI types: event parser, Flasher, ElevatedWriter, Controller, auto mode
    Tests/  xunit tests for the Kit

## Build and test

On Windows with the .NET 8 SDK:

    dotnet build Anathema.sln -c Release
    dotnet test Tests/Anathema.Tests.csproj

`Kit` and `Tests` are plain `net8.0` and also build on macOS and Linux. The tests that run the real flasher need a DEBUG
build of `anathema-flash` (release builds ignore the test hooks) and skip with a note when `ANATHEMA_FLASH` is not set:

    cargo build -p anathema-flash
    set ANATHEMA_FLASH=C:\path\to\target\debug\anathema-flash.exe
    dotnet test Tests/Anathema.Tests.csproj

They make a signed test release with `anathema-flash test-release`, use a plain file as the drive
(`ANATHEMA_FLASH_FAKE_DISK`, which also skips the administrator prompt), run fetch, disks and write through the
controller and compare the SHA-256 of the file.

## Make the package

Build `anathema-flash.exe` yourself (the script never runs cargo), then in PowerShell 5.1 or newer:

    .\build.ps1 -Flash ..\..\target\release\anathema-flash.exe -Out dist -Version 0.1.2

This runs `dotnet publish App -c Release -r win-x64 --self-contained true -p:WindowsPackageType=None
-p:PublishSingleFile=false`, copies the helper next to `Anathema.exe`, adds `LICENSE`, `THIRD_PARTY.txt` and `THIRD_PARTY_CRATES.txt`, and writes
`dist\Anathema-windows-x64-VERSION.zip`.

## Auto mode (CI)

`Anathema.exe --autorun` (or `ANATHEMA_FLASH_AUTORUN=1`) runs the whole flow with no window and no clicks: it takes the
first drive that is `ok`, types its name and writes. It exits 0 at Done and 1 on any failure. When
`ANATHEMA_FLASH_AUTORUN_LOG` is set, the next steps (or the failure) are written to that file. With
`ANATHEMA_FLASH_FAKE_DISK` set (debug helper only) no administrator prompt appears.
