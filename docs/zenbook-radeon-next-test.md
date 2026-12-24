# Zenbook S16 Radeon 880M: what the all-drivers stick's logs say, and the next GPU test

Source: the first all-drivers stick boot (first boot, 8 cores, kernel-prev.log, report.txt, boot.log). The only GPU
code on that stick was AnathemaRadeonProbe (`anradeonprobe=3`, read-only, 77 lines). No amdgpu code has run.

## What the logs show
- Identity: 1002:150e, subsystem 1043:1df3, rev c4, class 0x038000 (display, "other"), command 0006 (memory + bus master on), as planned.
- Config space BARs as macOS sees them: BAR0 64-bit prefetchable `0x8000000c:0` (= 0x0000_0000_8000_0000), BAR2 64-bit prefetchable
  `0x9080000c:0` (= 0x9080_0000), BAR4 I/O 0x1000, BAR5 memory 0xdc100000 (mapped fine, 512 KiB). Windows had BAR0 at 0x80_0000_0000, BAR2/5 at
  0xDC000000/0xDC500000, and xboot's framebuffer is "2880x1800 at 0x8000000000". So BAR0 does not sit where the boot framebuffer says it does.
  **Open question 1**: did the firmware or IOPCIFamily move BAR0 below 4 GiB (log shows a moved BAR, not a mis-print: the high dword is 0)?
  AnathemaRadeonP0 prints each BAR's real address and length (`BAR 0x10: 0x..., N KiB`), which answers it. If BAR0 moved, the old framebuffer
  address is dangling and the display guard's plan (VRAM kept over the boot framebuffer) has to use the new aperture.
- VRAM: MMHUB FB_LOCATION_BASE 0x8000, TOP 0x801f in 16 MiB units = MC 0x80_0000_0000 to 0x80_1FFF_FFFF = **512 MiB**, the smallest UMA
  setting. FB_OFFSET 0x660 = 0x6_6000_0000 = 25.5 GiB: the carve-out sits at the top of RAM (24 GiB + MMIO hole), which fits "Physical memory 23804 MB".
  A 2880x1800x4 framebuffer is 20 MiB, so the guard's rule (at least 8 MiB of VRAM left after the reservation) holds. BIOS UMA is still worth raising.
- Link: PCIe max code 4 x16, trained code 4 x16 (an internal link; nothing to tune).
- Interrupts: MSI cap at 0xa0 (64-bit, 4 vectors capable, not enabled), MSI-X cap at 0xc0 (4 vectors, not enabled). amdgpu asks for one vector.
  **Open question 2**: the kext's irq path (`aks_irq_is_msi`) was written against MSI; whether it also takes this function's MSI-X is untested.
- IOMMU: `iommu-parent absent`, and an IVRS table exists (AMD-Vi declared by the firmware); the extended caps at 0x2b0 ATS, 0x2c0 PRI, 0x2d0 PASID are
  present. macOS has no mapper for it (`dart=0`), so DMA is by physical address (the kext handles a missing IOMapper). If the firmware left AMD-Vi
  translating, GPU reads of system memory would fail and look like a PSP or ring timeout.
  **Open question 3**: nothing in these logs says whether AMD-Vi is on. A PSP/ring failure with sane registers is the sign.
- VBIOS: ACPI table VFCT is present (0x5484 bytes at 0x6E253000), so amdgpu's VFCT path has something to read (P0 checks that it holds an image
  for this function and that ATOM validates).
- ACPI platform: on this stick it is ours (`net.summyt.anathema.acpi`, "27.3 has no x86 AppleACPIPlatform"). PR 343's two Info.plists named
  `com.apple.driver.AppleACPIPlatform`, which is not in the collection (the collection linker drops a missing library silently). First fix tried
  (depend on `net.summyt.anathema.acpi` 1.0.0) failed on the stick: that kext has no OSBundleCompatibleVersion, so IOKit refuses it as a library
  ("not compatible with requested version 1.0.0", load error 0xdc00800e). **Now**: the plists declare no ACPI dependency at all. `AcpiGetTable` is
  still resolved at collection link time (the linker searches every kext's exports after the declared libraries), and the kexts only start when
  a PCI device matches, long after the platform is up.
- Not GPU, same run: the stick ended with launchd's own reboot at 545 s and a reset with no hook (report.txt). Nothing in the Radeon lines is near it.

## Result of the first GPU boot with the amdgpu kexts (radeonprobe=mmindex, 2026-12-19)
Both kexts loaded (after dropping the ACPI library dependency, see above); no `xkpi` panic; the kext collection stayed under the log-area limit.
- BARs, as IOKit sees them: BAR0 0x80000000, 256 MiB; BAR2 0x90800000, 2 MiB (doorbells); BAR4 I/O 0x1000; BAR5 0xdc100000, 512 KiB.
  So open question 1 is answered: BAR0 really is below 4 GiB and only 256 MiB of the 512 MiB VRAM is visible through it. The boot framebuffer
  address passed to the kernel (0x8000000000) is neither in BAR0 nor in the carve-out (0x6_6000_0000), see "Guard" below.
- VRAM 512 MiB (RCC_CONFIG_MEMSIZE), IP_DISCOVERY_VERSION 2, table v3, 40 blocks, read through MM_INDEX (the table is past the 256 MiB aperture).
- Versions: GC 11.5.0, DCN (DMU) 3.5.0, PSP/MP0/MP1/MP2 14.0.0, SDMA0 6.1.0, VCN (UVD id) 4.0.5, VPE 6.1.0, NBIF 7.11.0, MMHUB 3.3.0, OSSSYS 6.1.0,
  HDP 6.1.0, ATHUB 3.3.0, LSDMA 6.1.0, UMC 11.6.0 x2, SMUIO/THM/FUSE/CLKA 14.0.0. These are the values the 150E patch was written for; the 13 firmware
  names (gc_11_5_0 x7, psp_14_0_0 toc/ta, sdma_6_1_0, vcn_4_0_5, vpe_6_1_0, dcn_3_5_dmcub) match the 12 embedded files plus the never-embedded DMCUB.
- VBIOS: VFCT 21504 bytes, ATOM ok. IOMMU/MSI-X questions are not answered by this run (nothing used them yet).
- amdgpu itself: `AnathemaRadeon: kmod start ... 0.1.0` and nothing else, as designed without `radeon=`.

## Next step: `radeon=discovery`
Boot args for that boot: keep the stick's args, **replace `radeonprobe=mmindex` with `radeonprobe=off`**, add `radeon=discovery`. Both P0 and amdgpu use the
MM_INDEX/MM_DATA pair; P0 runs at kext start and amdgpu on its own thread, so the two must not run in the same boot (P0's table is already captured above).
Keep the 900 s watchdog on for this and later stages. Two boots, as before: the first run's log is saved by the loader at the second boot.

What happens (code: `xkpi_amdgpu.c`, `lkpi/lx_pci.c`): the kext embeds 12 firmware files, binds amdgpu to c4:00.0 (amdgpu's class-match entry for display-other 0x0380
takes it; `supported[]` accepts 150E), maps BAR5 (registers), BAR2 (doorbells) and BAR0 (256 MiB aperture), reads VFCT, runs IP discovery, `early_init` of COMMON, GMC,
IH, PSP, SMU (PSP asks for psp_14_0_0_toc.bin and psp_14_0_0_ta.bin; SMU and GMC need no file), then the stage gate: the display guard reads the DCN pipes and
MMHUB (read only), logs its plan and the stage stops with -EBUSY on purpose. The error path unwinds amdgpu. No hw_init of any block runs; the only hardware writes are
MM_INDEX/MM_DATA (as P0 did) and PCI command-register set-up (memory + bus master are already on).

Expected log, in order (grep `AnathemaRadeon:`):
- `firmware: 12 files embedded`; `stage discovery: ...; ip_block_mask 0x1f`
- amdgpu's own lines (`amdgpu 0000:c4:00.0`...): asic IP discovery, the 5 IP blocks it keeps with `dc=0` (soc21_common, gmc_v11_0, ih_v6_1, psp, smu).
- `guard: BAR0 0x80000000+0x10000000`; `guard: VRAM 512 MiB at MC 0x8000000000, CPU 0x660000000; boot framebuffer 0x8000000000+...`; four `guard before: pipe N ...` lines;
  eight `MMMC_VM_*` lines (FB_LOCATION_BASE 0x8000, TOP 0x801f, FB_OFFSET 0x660 should repeat); then the plan line.
- `stage discovery stops here (amdgpu fails with -EBUSY on purpose)`, `amdgpu probe returned -16`, `guard after amdgpu's error path: scanout unchanged`, `radeon=discovery finished: -16`.

Guard: the plan counts a scanning pipe whose surface address lies in VRAM (MC 0x80_0000_0000 and up), and counts the boot framebuffer only if its address lies in the carve-out or in BAR0.
The loader's address (0x8000000000) is in neither, so expect `boot framebuffer outside VRAM (not counted)` unless a pipe's surface points into VRAM; either way
`scanout unchanged` after the stage is the pass condition, and the plan line shows what would have been reserved. If a pipe scans from VRAM and `cannot protect the panel` appears, later stages refuse to run (safe).
**Open question 4**: why macOS draws at 0x8000000000 when BAR0 is at 0x80000000 (is the console really visible on this run, or is it the stale Windows-era address?). The `guard before: pipe` lines
and a photo of the screen during the boot answer it.

What a failure of this step looks like (new in this step, besides the list below):
- `no firmware psp_14_0_0_toc.bin` or `request_firmware ... failed`: the embedded set does not match; check `firmware.txt` in the kext's build.
- `guard: DCN registers not readable ... refusing` or `DCN/MMHUB/NBIO not known after early_init`: wrong register segment bases for 150E (the guard reads DCN 3.5 offsets from discovery; they are the same table P0 read).
- `Unable to locate a BIOS ROM` / `atom` errors: VFCT image not matching function c4:00.0 (P0 said ok, so unlikely).
- Any `xkpi: PANIC`: an unimplemented layer function was reached; the line names it. Send that line and the 20 lines before it.

## Later steps (each needs a stick write and the owner's typed go; one boot each)
Done: P0 read-only, `radeonprobe=mmindex`. Next: `radeon=discovery` (above). Then `radeon=gmc`, `psp`, `smu`, `gfx`, `sdma`, each its own boot, only after the
previous one's log is read; add `,unload` once a stage is green. gmc is the first stage that runs hw_init (GART, MMHUB/GFXHUB, NBIO, interrupt ring) and the first that can blank
the screen; psp loads TOC and TA through the PSP ring and is where a still-translating AMD-Vi (open question 3) would show as a ring timeout.

## What a failed stage looks like
- Safe refusal: `stage X stops before any hardware init: the panel would not be protected` (the guard; nothing was written), or the guard line after the stage.
- Clean error: `amdgpu probe returned <negative errno>` then `finished: <n>`. -22 early means VBIOS/discovery unreadable (all-ones register reads = GPU asleep or wrong BAR).
- Contained panic: `xkpi: PANIC ...` then `stopped by a contained panic ... reboot before using the GPU`. Only the amdgpu thread stops; read the line, reboot.
- Hang: no more GPU lines, then the 900 s watchdog; next boot's report.txt shows "No reset hook ran" and the last checkpoint. A PSP, MES or ring timeout that
  retries for a long time looks like this. Expect gmc to be the first stage that can blank the screen.

## Risks to say plainly
- PR 343's stages gmc to sdma have never run on any hardware; discovery ran only on the 860M. The 880M is the same code with other firmware.
- First write to the GPU is MM_INDEX in step 2; step 4 writes much more. Keep the watchdog on and USB console/log capture working.
- 512 MiB VRAM leaves little room for amdgpu's own allocations; GTT (system RAM) takes the rest. Raise the UMA setting if gfx/sdma stages report VRAM allocation failures.
