# Handoff: native installer front ends (branch `claude/frontends-7bbe2a`)

Merged into the core-cli session on 2026-12-10. No builders or background jobs were started.

## State

| Piece | State |
|---|---|
| macOS (SwiftUI) | not started |
| Windows (WinUI 3) | not started |
| Linux (GTK4/libadwaita) | not started |
| TUI (ratatui) | not started. Old `crates/anathema-setup/src/bin/tui.rs` is untouched |
| Mock core | done: `apps/shared/mock/anathema-core` (Python) |
| Event schema | done: `apps/shared/events.schema.json` |
| Front end rules | done: `apps/shared/CONTRACT.md` (commands, safety rules, elevation, wording) |

Verified: `python3 apps/shared/mock/test_mock.py` passes (2 tests) on macOS. The schema and mock were written by
reading the core at `claude/core-cli-b21eff` ae02848. The mock has not been compared with the real binary's output.

Mock use: `ANATHEMA_CORE=$PWD/apps/shared/mock/anathema-core`, `ANATHEMA_MOCK_SCENARIO=ok|no-disks|bad-hardware|fetch-network|space|build-error|windows-build|write-error|admin`, `ANATHEMA_MOCK_SPEED=0..`.

## Next steps

1. A shared Rust crate (event parsing, runner, flow and safety rules) used by the TUI and GTK app.
2. `crates/anathema-tui` (replaces the old `bin/tui.rs`), `apps/linux` (its own cargo workspace, so the root build
   does not need GTK), `apps/macos`, `apps/windows` (a cross-platform .NET logic library plus the WinUI app, and a
   `windows-latest` workflow).

## Gaps found in the core or spec

- `build` fails on Windows (`platform` error), which breaks "everything on one device" for Windows users.
- The spec says about 40 GB free; the core warns that a full build needs about 90 GB.
- `write-stick` also needs `--out` (not in the spec table).
- A 32 GB stick is often about 31e9 bytes, so the contract filters at 30.5e9.
- The elevated write cannot stream stdout on macOS or Windows; the contract redirects it to a file.
- `check` reports no board name, so BIOS advice is generic.

## Toolchain notes

- This Mac: Xcode 27, Rust 1.99.1, dotnet 10 (cannot build WinUI), no xcodegen.
- `ssh debian-lan`: Rust 1.85, `broadwayd` present, no GTK4/libadwaita dev packages, 4.2 GB free (too little for a
  Flatpak runtime).
