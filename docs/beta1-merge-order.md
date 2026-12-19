# Beta1 installer stack: merge order

State checked 2026-12-19 against `main` at 8714498c. Conflicts come from trial merges in the order below, not from guessing.

Gate for each merge: CI green, mergeable, the previous row has landed. #341, #351 and the GUI also need a qemu e2e that reached the login window on that exact head sha, posted by the author on the hub.

| # | PR | Depends on | Conflicts with (after the earlier rows land) | CI | Blocker |
|---|----|-----------|----------------------------------------------|----|---------|
| 1 | #342 core flags (`build --installed`, `fetch --license-sha256`) | none | none on main today. Touches `build.rs`, `fetch.rs`, `lib.rs`. | green | draft: author marks ready |
| 2 | #354 hardware-check table (Realtek, I217/I218) | none | none (`check.rs`, `compat.json`) | green | none. Can land any time. |
| 3 | #341 online installer (Debian live image) | #342 at runtime (the bundle needs the flags). Contains #134's 5 commits. | none on main (`tools/m27/online`, docs only). Conflicts with #134. | green, 3 `build` jobs still running | draft. The qemu e2e on the hub (login window in 335 s) ran on 3cf9ecda and the range-fetch run on a cherry-pick stack. Head is 89a5ed61 and #353 (USB modes) was merged into this branch, so the author must repost an e2e on the final head. |
| 4 | #347 range fetch | #342. Contains #339 and #340 as its first two commits. | `lib.rs` (+ `http.rs`, `m27.rs` if #339/#340 land separately) | green | rebase onto main after #342 (`lib.rs` conflict) |
| 5 | #355 Cranelift default translator | #347 | `lib.rs` | red: `build (windows)`, `build (linux)`, `build (linux-tree)`; `same-image` skipped | fix the 3 build jobs, rebase after #347 |
| 6 | #351 `build --target` in-place write | #355 | `build.rs`, `lib.rs` | red: `Linux installer (GTK4)` (log shows only the cleanup step, may be a flake, rerun first) | rerun or fix GTK4, rebase after #355, qemu e2e on exact head |
| 7 | #328 allowlist, LC_ guard, 3.25 GiB headroom | #351 (same `build.rs`) | `PROGRESS.md` today, `build.rs` likely once the others land | none ran (conflicting, no checks) | rebase, CI has to run and pass |
| 8 | GUI installer, destinal fork `agent/gui-installer` (d4a1e573) | #341, #351 | unknown | no PR yet | PR not opened. Hub #1418 reports a 22 min qemu install to login on a stack without #328, so it needs a rerun on the final main. |
| 9 | #337 host apps become USB flashers + TUI (deletes Windows/macOS core paths) | #341 | none in a trial merge after #342, #354, #341 | green, mergeable | none: no e2e needed. Rebase on main if the earlier rows change shared files. Slotted last by the coordinator. |

## Not merged on purpose

- #134 (miguel's live USB base) is superseded by #341, which carries the same 5 commits rebased on main. It conflicts with #341 on 8 files, so it cannot land after it. Close it with a pointer to #341 once #341 lands. Authorship is preserved in the commits.
- #339 and #340 are the first two commits of #347. Both are clean on main and can land first if their author prefers, in which case #347 rebases and drops them. Otherwise close them when #347 lands.

## Notes

- Trial merges onto main in this order: #342, #354, #339, #340 and #341 apply cleanly. #347, #355, #351 conflict in `crates/anathema-core/src/lib.rs` (each adds to the same module and flag list), #328 conflicts only in `PROGRESS.md`. Each needs one rebase on the row above it.
- No release is published and the `revoked` and `core-beta1` drafts are not touched by any of this.

- #356 (menu 7 boot entry, installer.py) is stacked on #341's branch and conflicts with it today. It follows #341 and is slotted by the coordinator. #354 is slotted right after #342.
