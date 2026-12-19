# Zenbook S16 (Radeon 880M, 1002:150E): GPU and Wi-Fi stack, state of 2026-12-19

Branch `freebsd-amdgpu-150e` = `agent/zenbook-26c62` + upstream PR 343 (amdgpu from drm-kmod) + 150E support +
PR 344 (MT7925 in AnathemaWiFi) + PR 323 (Metal on Vulkan). AnathemaStrixCore (Shrewdzl import) is gone from this branch.
Nothing here has run on the laptop. Hardware steps need the owner's typed go and a stick write.

## Layers, bottom to top

| # | Layer | Where | State |
|---|---|---|---|
| 1 | Firmware (12 files, SHA-256 pinned, linux-firmware 20261019) | `AnathemaRadeon/fetch_firmware.py`, `RADEON_CHIPS=strix` | fetched, hashes match, embedded in the kext build (`firmware.txt`) |
| 2 | Kernel core: amdgpu on a linuxkpi layer, stages discovery, gmc, psp, smu, gfx, sdma | PR 343 + our 150E patch | full kext builds (8 MB with firmware, 109 panic stubs, XNU 12377.121.6 headers); host self-tests pass; never run on 150E |
| 3 | Read-only probes | AnathemaRadeonProbe (ours), AnathemaRadeonP0 (PR 343, builds) | not run on this laptop with P0 |
| 4 | **User-space gate to the core (missing)**: an IOUserClient that exposes BO alloc/map, GPU VA map, command submit, fences | nothing yet; PR 343 is P1a: no /dev node, no GEM mmap | to design; see below |
| 5 | Vulkan: Mesa RADV with a Darwin winsys on that gate | not in the tree (Cobalt64's `mesa-patches` are the reference) | not started |
| 6 | Metal: Metal.framework plugin, AIR to SPIR-V, on any Vulkan device | PR 323, `tools/m27/metal` | merged here; runs on lavapipe or Venus in QEMU, never on a Radeon |
| 7 | Display: DC is off, panel stays on the boot framebuffer | | out of scope until 2 to 6 work |
| W | Wi-Fi MT7925 | PR 344 (AnathemaWiFi mt76 backend, connac3) merged here, host tests pass; our AnathemaMT7925 bring-up kext stops at firmware download | never run on the card |

## What can be done without the laptop
- Metal on the CPU: PR 323 on lavapipe needs no GPU driver at all. It can be tried on the laptop as soon as it boots, and it
  checks the Metal layer separately from amdgpu.
- Layer 4 design and host tests (ioctl struct layout, BO table, VA allocator, fence table) against xb_host.c.
- Wi-Fi: both MT7925 paths exist; pick one per stick (both match 14c3:7925). PR 344 is the further along.

## What blocks the rest
- Layers 5 and 6-on-Radeon sit on layer 4, which sits on layer 2 getting rings to pass their tests. gfx and sdma stages have never
  run on any hardware. The plan's old step 6 (one verified GPU write) is still the line that decides whether to go on.
- amdgpu's GEM mmap and dma-buf paths are panic stubs in PR 343 (`reach.py`); layer 4 has to replace them.
- No public xnu tag for 27.3 (13432): headers here are 12377.121.6, which is enough for the link check, not for a boot.

## Order
1. Boot with `radeonprobe=` (P0), then `radeon=discovery`. Compare the real IP table to `host-tests/test.c`'s Strix table.
2. `gmc`, `psp`, `smu`, `gfx`, `sdma`, one boot each. Stop at the first failure and read the log.
3. Only after `gfx` ring tests pass: layer 4, then RADV, then Metal on RADV.
