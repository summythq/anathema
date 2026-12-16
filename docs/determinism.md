# Determinism: what has been checked

Measured on an M1 (8 GB) with core `149de786` (`agent/bundle-v5.1`), tree path, one account (same password salt).

| Build | Runs | Result |
|---|---|---|
| `--aot none` | twice | same image sha `b3afd51dc9f5b177e5b82d779b1493704e18659bd2b36a665908bb3fd697e405`; kernel, ESP and manifest identical |
| 50 programs recompiled (`m27aot`, C backend with clang) | twice from nothing | same image sha `cab5bfcc50436ee1d3dccba6120c6ebb44129ea60bf8e4b84ec97cce18a4bdac`; the x86 outputs, kernel and ESP have no differences |

The two recompiling runs used different out folders, different disks and 12 against 4 jobs. Only the per-binary `.log`
files under `out/aot` differ, because they print the out path.

The system sha (every file of the volume except the account's; from summythq/anathema#244, added to the tested core
for this check) was also equal: `34c4b70a9ddb5583026c0c171ba2343a8b8b589d72e6e60fa667d4aa14933b0d`, with identical
file lists (457701 lines).

## Limits

- One machine and one clang. Nothing here says another clang version or another host gives the same bytes.
- Same account salt. The salt is random for each new out folder, on purpose, so two users' images differ.
- 50 programs were recompiled, not the full set.
