# NVClean: plan and status update (for the main session)

Written 19 Dec 2026 from a side session while m1guelkx is travelling. Sources: branch `agent/nvclean`, PR #334, and the
#dev-chat discussion of 18 Dec. Nothing below has been changed in the repository; these are decisions and notes.

## 1. Where it stands

- `agent/nvclean` (commit `4033433`, build id `8487728b4d03`): clean-room, MIT display driver for Turing. It runs NVIDIA's
  open kernel modules 620.70.06 (the full RM) and the GSP firmware under NVClean's own macOS OS layer.
- **One** native boot on a GTX 1650 (TU116, `10de:2188`) to the desktop at 1920x1080, 144 Hz over DP (Odyssey G30B),
  on 18 Dec. No repeat boots yet, no other cards, no HDMI, no 26C62.
- No acceleration. WindowServer composites in software. Don't publish an accelerator until a Metal driver stands
  behind it (WindowServer aborts otherwise).
- `anathema-core` does not know NVClean yet (HANDOFF.md, "Put it in a kext collection").

## 2. Decisions taken in #dev-chat (18 Dec)

destinal proposed porting nouveau instead. After discussion it was agreed:

1. **Turing and newer: keep NVClean (NVIDIA's open RM underneath).** No port of Linux's DRM/GEM/TTM/dma-fence/
   drm_sched/GPU-VM or of nouveau's Linux uAPI.
2. **One native macOS user-client interface** (an `IOUserClient` on `NVCleanGPU`) with no Linux code behind it, whose
   *semantics follow nouveau's uAPI closely*: memory objects (GEM_NEW/GEM_INFO-like), VM_INIT, VM_BIND, EXEC,
   syncobj-style fences, GETPARAM, channel allocation, plus IOSurface import/export and mapping. Implemented on top of
   RM objects (VA spaces, GPFIFO channels, the usermode doorbell, memory allocations).
3. **One Darwin backend for NVK** (Mesa, MIT), driving the interface, under destinal's Metal-on-Vulkan (AnathemaMetal)
   layer. It should be an **nvkmd backend** (NVK's kernel-driver abstraction, Mesa 25.0+; verify in
   `src/nouveau/vulkan/nvkmd/`), not only a winsys.
4. **Pre-Turing (Maxwell first, e.g. GTX 970):** destinal's side ports only nouveau's nvkm hardware layer (MIT) as a
   **separate kext**, on a small macOS OS layer. NVClean is untouched by it.
5. **Licensing for nouveau files:** imported only where the file itself is MIT, checked per file and recorded in
   `THIRD_PARTY.md`. Anything GPL-only gets a clean-room replacement.

### Conditions m1guelkx asked for (confirm they were adopted)

- **Order:** user-client interface -> NVK backend -> accelerated Turing desktop **first**. Maxwell may run in parallel
  but must not slow Turing down or shape the shared interface. Label Maxwell as low performance: nouveau cannot
  reclock second-generation Maxwell or Pascal (no signed PMU firmware), so they stay at boot clocks.
- **Fences: timeline syncobjs from day one**, not binary only (Vulkan 1.3 timeline semaphores).
- **The interface has a version number and a feature-query call** from the first commit (two very different drivers
  sit behind it).
- **VM_BIND semantics:** user space (NVK) manages its own GPU virtual addresses; the kernel does not choose them.
- **The licence check covers included headers too:** nvkm files include Linux headers and helpers (lists, locks, DMA,
  firmware loading), many of them GPL. Those need replacements even when the nvkm file itself is MIT.

## 3. PR #334 (Eric Duprey, 18 Dec): new NVClean work, not merged

Commits on top of `4033433`:

| Commit | What |
|---|---|
| `6b055bb` | Blackwell GB20x support, **untested on hardware**. Family told by PMC_BOOT_42; per-family register table (BAR1 bind 0xB80F60/64, PRAMIN 0x10FD40, page-table format 3); GA10x GSP firmware read from `/private/var/db/nvclean/` (pinned SHA-256); RM limited to the first 256 MB of a large BAR1 (`nvc_bar1mb`); Ampere/Ada refused unless `nvc_untested=1`; `tools/hostcheck.c` checks Turing's register values unchanged |
| `38dd5bd` | `nvc_mock=1`: a mock NVIDIA device for QEMU, no NVIDIA code run; NVClean's own BAR1 test and hand-over as numbered steps; `nvc_mock_fail=` / `nvc_mock_hang=` failure injection |
| `533f7d2`, `3c21c27` | mock record fixes |
| `7a1c83a` | fixes from the mock's failure scenarios: console info validated, a card that fell off the bus is named, safer screen clear after a failure, family line for every card |

**Finding from the mock (important for big cards):** macOS 27.3's IOPCIFamily configurator gives a BAR1 of 2 GiB or more
a garbage upper half, so NVClean leaves the card alone. Proposed fix in the loader (xboot, not written): shrink BAR1 to
256 MiB through the Resizable BAR capability before macOS starts. Until then: Resizable BAR off. See
`docs/BLACKWELL-TESTS.md` in the PR.

### Provenance problem: must be decided before merging

`6b055bb` and `38dd5bd` say they use "dirty-team facts from nv-cleanroom/spec (released before NVClean's owner agreed
to such notes)", notes from a team "that has read another driver" (almost certainly NullMoth's, PolyForm
Noncommercial). NVClean's HANDOFF rule says NullMoth details must not go into code, issues, commits or agent prompts.
The spec is not in the repository, so it cannot be audited.

Recommended handling (m1guelkx to decide):

1. **Adopt a written dirty-team policy** like `tools/m27/kext/AnxWiFi80211/README.md`, and require every fact taken from
   the notes to carry a comment naming the file and line in NVIDIA's open modules 620.70.06 where it was confirmed.
   NVIDIA's MIT code becomes the source of record. (Alternative: someone who has not seen the spec re-derives the
   Blackwell table from NVIDIA's open modules alone.)
2. **Split the PR:** the mock hook and the failure fixes first (check `38dd5bd`'s register details, it also cites the
   notes), Blackwell after step 1.
3. **Blackwell behind `nvc_untested=1`** until it has booted on real hardware.
4. **Boot the PR on the GTX 1650 before merging:** family detection changed for every card; hostcheck checks
   register values, not a boot.
5. Fix the stale "What you need" table in HANDOFF.md (still says RTX 30/40/50 are refused).

## 4. Next steps, in order

**On the GTX 1650 (when back):**
1. Boot current `agent/nvclean` 10 times (warm and cold), record every `result` line.
2. Forced-failure test on real hardware: `nvc_stop=N` must bring the boot screen back. Also `nvc_60hz=1`, HDMI.
3. Boot PR #334's build on the 1650 (regression check for the family-detection change).

**No card needed:**
4. Add NVClean to `anathema-core` (`OPTIONAL_KEXTS` in `crates/anathema-core/src/kc.rs`, off by default), per HANDOFF.
5. Resolve #334's provenance (section 3), then merge in the split order.
6. Write the user-client interface spec (section 2 plus conditions), agreed with destinal's AnathemaMetal work and
   whoever ports NVK, **before** writing code.
7. Implement it on NVClean (Turing), then the NVK nvkmd backend.
8. Later: xboot Resizable BAR shrink for large BAR1; robustness (hot-plug, mode changes, sleep and wake).

## 5. Clean-room reminder

Allowed sources: NVIDIA's open kernel modules (MIT), Mesa's NVK and nouveau (per-file MIT check), Apple's open source
(xnu, IOGraphics), MacKernelSDK, this repository, own test results. Not NullMoth, and not notes derived from it unless
the policy in section 3 is adopted. Never commit NVIDIA firmware, a built kext or a kext collection.