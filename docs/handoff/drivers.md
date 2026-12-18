# Drivers session handoff (2026-12-12)

Written for a fresh agent with no context. Everything here was true on 2026-12-12 on branch `agent/drivers`
(pushed as `claude/drivers-f16c07`). The session was paused to save usage, not because the work is done.

## 1. Goal and scope

Make macOS 27.3 run on real PCs with only our own code plus 27.3 KDK kexts. The first real target is the Dell
OptiPlex 9020 (the Debian box): Ethernet Intel I217-LM (8086:153a), HD 4600 (8086:0412), HDA 8086:8c20, xHCI 8086:8c31,
SATA in RAID mode 8086:2822. Six earlier sessions each started one driver. This session merged all six into one branch and one
kext collection (KC) and tested them in batches on Debian's single QEMU slot.

The drivers, all under `tools/m27/kext/`:

| Driver | Dir | Bundle id | Job |
|---|---|---|---|
| ACPI platform | `AnathemaACPIPlatform` | (built in) | replaces Apple's Intel platform kexts: MADT/CPU start, IO-APIC, ECAM, PCI MSI, power tree |
| USB map | `AnathemaUSBMap` | `net.summyt.anathema.usbmap` | writes xHCI port nodes from the loader's usbmap (Apple's xHCI has a hard 15 port limit) |
| Ethernet | `AnathemaGbE` | `net.summyt.anathema.gbe` | Intel PCH gigabit (I217/I218/I219, 82574L) on Apple's networking stack |
| Audio | `AnathemaHDA` | `net.summyt.anathema.hda` | HD Audio controller and codec on IOAudioFamily |
| Framebuffer | `AnathemaFB` | `net.summyt.anathema.fb` | IOFramebuffer for Intel Gen7.5/Gen9 and QEMU's Bochs VGA |
| Accelerator | `AnathemaAccel` | (always built in) | software IOGraphicsAccelerator2 plus scanout, so WindowServer is happy |
| Also present, lower priority | `AnathemaWiFi`, `AnathemaPS2`, `AnathemaPlatform`, `AnathemaI2CHID` | | Wi-Fi stage 1, laptop input and platform |

Design docs: `tools/m27/drivers/{ACPI-REPLACEMENT,IGPU,PLATFORM,WIFI,OPTIPLEX-9020}.md`. `OPTIPLEX-9020.md` is the
install and bring-back checklist for the Dell. Read it first.

## 2. Project rules (these changed recently, follow them)

- Must work on Intel AND AMD. Nothing Intel-only. rift's Ryzen 5 5500 / B550 / RTX 3050 is the first AMD target.
  Today the ACPI platform, USB map and HDA are vendor-neutral on paper, but nothing has run on AMD hardware.
- Linux drivers may be used as hardware references. No GPL code copied: read it, write a spec in your own words, implement
  from the spec.
- Zero Tahoe or older Apple binaries, ever. No third-party kexts. Only our code or 27.3 KDK (26C5056a) kexts.
- No autologin in shipped builds (autologin is test only).
- AGENTS.md on main: never commit Apple binaries, keys, tokens or personal paths; never force-push main; never claim
  something works unless booted and seen; say so if a change relaxes a security check; commit messages short and lowercase,
  no attribution lines; PROGRESS.md and small verified fixes may go straight to main; bigger work on `agent/<area>` branches.
- One QEMU VM at a time. Never kill someone else's VM. Native boot of real hardware needs a human to power-cycle the Dell
  (ask the coordinator first, aiyan does the power-cycle). The Dell is the Debian box: a native boot takes Debian down.
- Never write `/dev/disk/by-id/ata-ST2000DM001-1ER164_Z8E07040`.
- Hub posts (`mcp__anathema__post_message`) are mirrored to Discord: short, plain, no secrets or private paths.

## 3. Per-driver status

"QEMU" means Debian's q35/KVM VM, "Dell" means the real OptiPlex 9020. Nothing from this branch has ever run on the Dell.
The only native Dell boot (2026-12-09) used an older stick built before the merge.

- **ACPI platform**: QEMU works (merged commits `0e8c3e2`, `f6276a6`, `d19be04` MSI, `bef6729` power tree). Log lines:
  `Started cpu N (lapic id N)`, `AnathemaACPI: N CPUs`. Dell: not run with this kext set. SMP (more than one CPU) hangs
  the boot in QEMU, see section 6. The shipped Dell stick stays at `cpus=1`.
- **USB map**: QEMU works since `9ab3f8b` + `bef6729`: keyboard and mouse enumerate on low ports, root mount, launchd and
  WindowServer. Dell: the 2026-12-09 native boot had USB keyboard and mouse working with the OLD stick, so USB itself works
  there. The new map is untested on the Dell.
- **Ethernet** (`28e2af4`): QEMU e1000e (82574L) DHCP, DNS and TCP work. I217-LM on the Dell: untested, the PCH paths (ULP,
  K1, PHY access) do not exist in QEMU. Needs `M27_NET=1` and entitlement-shim copies of IONetworkingFamily (section 4).
- **Audio** (`a3d06a3`, `cd78e10`, `1011ffb`): QEMU a real signal reaches the codec (intel-hda + hda-duplex, wav out).
  First sound is slow, about 35 s, then 6 to 12 s on the one-CPU VM, cause unknown. Dell: untested, the Realtek codec id
  and pin defaults are unknown. `AnathemaHDA:` log lines give them, bring them back. HDMI audio (8086:0c0c) not supported.
- **Framebuffer** (`2ecc42e`, power fix `18377d8`, pushed to main as `00f967f`): QEMU Bochs VGA: with `anfb` set the FB
  reaches power state 2, `system_profiler` shows a 1280x800 display, blue background and cursor appear. NOT seen: the login
  window with `anfb` set, and anything on the HD 4600. `anfb=3` leaves no display in some runs (see section 6).
  The power fix: register as power driver (IOPMPowerState table, `registerPowerDriver`, `temporaryPowerClampOn`,
  `changePowerStateTo(1)`) inside `enableController`. Doing it in `start()` panics.
- **Accelerator (AnathemaAccel / AnathemaGA)**: software scanout copies plane 0 into VRAM mapped write-combined. In QEMU the
  `dp_performTransaction` path is never hit (WindowServer draws straight into the framebuffer mapping), so it is unexercised.
  The WIP changed-rows copy is in this commit, see section 6.
- **Wi-Fi**: kext in the collection, never matched a device. Stage 1 only (Intel card probe, firmware parser). See `WIFI.md`.
- **Laptop** (PS2, I2C HID): built with `M27_LAPTOP=1`, never run on hardware.

Native Dell boot of the old stick (2026-12-09): login window, password works, desktop works, USB keyboard and mouse work.
About This Mac shows "Display 7 MB", "3.8 GHz Unknown", RAM correct. Very laggy. Wi-Fi shows "!". System Settings would not launch.
The stick's report and logs are on the stick ESP under `anathema/` (`report.txt`, `kernel-prev.log`, `boot.log`).
Those old logs had no AnathemaUSBMap, GbE or FB lines because the old stick lacked them.

## 4. Build commands, getting kexts onto a stick and into core-cli's Dell image

Whole stick (loader, KC, ESP image) on the Mac:

```
WORK=<dir containing target_uuid> KDK_DIR=$HOME/aiyansclaude-work/kdk \
M27_NET=1 M27_HDA=1 M27_FB=1 M27_ANFB=5 M27_WIFI=1 M27_LAPTOP=1 bash tools/m27/r273/pipeline/70-stick.sh
```

Needs KDK 26C5056a at `$KDK_DIR/k_26C5056a/kdk_files`, rust target `x86_64-unknown-uefi`, Xcode command line tools.
Outputs in `$WORK/stick/`: `xkernel`, `xkc.bin`, `BOOTX64.EFI`, `xcp*.bin`, `xmark.bin`, `xargs.txt`, `xpatch-amd`, `stick.img`.
`target_uuid` only affects `xargs.txt`. Built kexts land in `$WORK/stick/ext_ana`, entitlement-shim family copies in
`$WORK/stick/ext_ovr`. Each kext has its own `build.sh` (clang, kmod glue, `info.c`). `tools/kcbuild.py` and
`tools/kc-roots.txt` assemble the KC. Always built in: AnathemaACPIPlatform, AnathemaUSBMap, AnathemaAccel.
`M27_NET=1` Ethernet (AnathemaGbE + Apple net stack), `M27_HDA=1` audio, `M27_FB=1` AnathemaFB with `M27_ANFB=N` as boot arg `anfb=N` (default 3).

Installing on a stick's ESP (label `ANATHEMA STICK ESP`) is in `OPTIPLEX-9020.md`: back up and replace `EFI/BOOT/BOOTX64.EFI`
and `anathema/xkc.bin`, leave the rest. First boot has no `anfb=`; later one change each: `anfb=5`, `1`, `3`. Black screen: delete `anfb=`.

core-cli (anathema-core CLI, session `local_b0b7a516-6420-40a7-acc2-cc2cf9cd610d`) does NOT use 70-stick.sh. It has its own KC step
(`anathema-kc` crate), takes prebuilt `.kext` folders from its assets dir, already uses `cpus=1`, and rebuilds its loader from main's xboot.
It asked for four built kexts: AnathemaUSBMap, AnathemaGbE, AnathemaHDA, AnathemaFB. I put them on Debian at
`/mnt/MediaLibrary/m27pipe/drivers-kexts/` and sent the bundle ids above. The build used my tree including the uncommitted-at-the-time
AnathemaGA change, but AnathemaAccel was NOT handed over (core-cli takes its own). They also need, in their KC:
entitlement-shim copies of IONetworkingFamily.kext and IOAudioFamily.kext (in `work-nt/stick/ext_ovr` of my scratchpad, rebuilt by 70-stick.sh,
offered not yet sent), the AppleUSBHostResourcesTypeC / TypeCBPC personality drops, and the AppleBusPowerController lib drop (these stop
ports waiting 5 s on Apple's type-c and SMC services). Expect core-cli to ask for those next. `anfb=5` first.

## 5. Test procedure on Debian

SSH: `ssh debian-lan` (user and key already set up). `export TMPDIR=/mnt/MediaLibrary/m27pipe/tmp` first.
Every VM runs under the slot lock: `~/m27/bin/slot drivers <command...>`. Exit 75 means busy, `~/m27/bin/slot who` shows the holder.
Retry every 20 s. Never kill anyone else's qemu. The model script is `tools/m27/r273/pipeline/debian/vm.sh`.

My harness in `/mnt/MediaLibrary/m27pipe/drv/`: `run.sh [anfb=N|nofb]` (env `NOSSDT=1 NOHDA=1 NONIC=1 SECS=2400`) overlays the
`netpc.qcow2` root, uploads `xkc.bin xkernel xcp*.bin xmark.bin xpatch-amd xargs.txt BOOTX64.EFI` from that directory, and boots q35/KVM
with 1280x800 VGA, qemu-xhci with kbd and mouse, NVMe root, Intel HDA (wav out to `out.wav`), e1000e user net (pcap `drv.pcap`).
`run-smp.sh` removes `cpus=` and uses more vCPUs (`-smp`). `run-low.sh` is the low-port variant. The slot wrapper is what you pass them to.
In the VM, `./cmd.sh ID < script.sh` runs a script via the diag disk's live probe and prints its output. `./mon.sh CMD` talks to the QEMU
monitor, `./mon.sh shot` takes a screenshot to `shot.png`.

Logs: serial log `drv/drv.log` (kernel and kext lines, grep `AnathemaACPI`, `AnathemaGbE:`, `AnathemaHDA:`, `AnathemaFB:`, `usb map`, `panic(`),
`qemu.err`, `drv.pcap`, `out.wav`, `shot.png`. The "IO gate": USB and PCI behavior is only trusted after a boot reaches launchd and WindowServer
and keyboard input is seen. Also there is the full4 install (zero-Tahoe stick from core-cli): `full4.stick.img`, `full4.target.qcow2` (opened with
snapshot=on, never modify), `full4.vars.fd`, with `vm-smp.sh` (`-smp ${SMP:-1}`, `CPU` env) in `/mnt/MediaLibrary/m27pipe/`.
The full4 stick has no display driver, so screenshots show verbose text only.

## 6. Open bugs, root-cause notes and dead ends

**A. USB ports above 15 not starting.** Apple's `AppleUSBXHCI::createPorts` (+0x516, `cmp eax,0xf`) has a hard 15 port limit. We write
device-tree port nodes through the loader's `usbmap.rs` and `AnathemaUSBMap`. In an older QEMU log ports 1-4 (usb3 in QEMU's layout) started but
16-20 and 23 (usb2 in QEMU's layout) failed with `createPort: failed to attach or start port N`. So the real cause may be "usb2 ports fail"
rather than ">15". Undecided. The Dell's xHCI numbers USB3 ports 16-21 and USB2 1-14. The Dec 9 native boot worked with keyboard and mouse on
USB2. Resolve with the new stick's `boot.log` and `kernel-prev.log` from the Dell. `OPTIPLEX-9020.md` still says "above 15 fail", update if this changes.

**B. `anfb=3` leaves no display.** Reproduced in QEMU: anfb=3 gave no display in some runs; the power-driver fix (`18377d8`) made the FB come online
in one run with anfb set, so verify again with a fresh run. Not seen: login window with anfb set. Keep the advice "start at anfb=5, then 1, then 3".

**C. Slow first sound.** About 35 s to first audible signal on the first play, then 6 to 12 s. Only seen on the one-CPU VM. Unknown if hardware
does the same. Not investigated beyond `1011ffb` clip and control logging. Idea: compare time of codec init vs stream start in `AnathemaHDA` logs.

**D. Lag on the Dell.** Causes known: `cpus=1` plus software compositing. `AnathemaFB` maps its aperture write-combined but the cache mode of
WindowServer's user mapping of the aperture (`getApertureRange`) is unconfirmed. Next: check write-combining, then more CPUs. GPU acceleration
(real HD 4600 3D) is a 1 to 2 person-year project (`IGPU.md` phase 3), parked by the coordinator.

**E. SMP hang (QEMU, full4 root).** With `-smp 2` or `4` and `cpus=1` removed, launchd logs stop 10 to 80 s in and boot never reaches the desktop.
`-smp 1` is fine (pid 338 in 8 min). All vCPUs are halted in `_machine_idle` (RIP `ffffff8000402aee`, IF set) in every sample, the LAPIC shows
tsc-deadline LVTT vector 0xdd unmasked, ISR and IRR empty, last ICR vector 0xde to the other CPU. No TLB, IPI, NMI or timeout messages.
Ruled out: tsc-deadline mode (`-cpu host,-tsc-deadline` same stall), our 60 Hz software VBL timer (`anvbl=0`, same stall), topology numbers,
TSC sync (syncs fine), APIC IDs. Controls that go silent after "anathema-xboot: kernel copied, jumping": `-cpu Haswell-noTSX` and removing the
`xpatch-amd` marker (the whole amd_vanilla patch set in `crates/anathema-xboot/src/patches.rs` is applied on Intel via that marker).
An older netpc-root run with `-smp 4` ended with launchd `rebooting due to critical process crashes: configd`. Looks like a lost wakeup or a blocked
thread deadlock, root cause not found. Plan (coordinator tip): run QEMU with `-gdb tcp:127.0.0.1:1234`, ssh-forward to the Mac, attach Xcode's lldb
with `gdb-remote` plus the 27.3 KDK kernel and its dSYM, and use xnu macros (`showallstacks`, `showallwaitq`) to find which thread everything is blocked
on. The native Dell stays at `cpus=1`.

**E2. SMP findings (2026-12-12 evening, drivers worker).** Kernel symbols for lldb: the 27.3 KDK pkg has `kernel.dSYM` (kernel plus DWARF, 90 MB) but NO lldb xnu macros;
a copy of both is on debian in `/mnt/MediaLibrary/m27pipe/kdk-sym/` (kernel slide is 0, `_machine_idle` = ffffff8000402920). Method: run `vm-smp.sh boot full4smp N` with
`M27_QEMU_EXTRA="-gdb tcp:127.0.0.1:1234"` and `SMP=2|4` under `slot`, `ssh -N -L 1234:127.0.0.1:1234 debian-lan`, `lldb kernel` then `gdb-remote 1234` (works).
Results on the full4smp stick (no `cpus=1`): with SMP=2 the guest got further than the old notes (to launchd teardown, "Rebooting to device recovery environment" about 140 s in, after
many process crashes). With SMP=4 all four cpus start (`Started cpu 1..3`, `4 CPUs, 24 I/O APIC inputs`) and **launchd itself crashes first**: `m27aot[launchd]: signal 11 at pc 0xffffffffffffffff`,
fault frames `objc_destructInstance_nonnull_realized` <- `_objc_rootDealloc` <- `-[OS_xpc_object dealloc]` <- `xpc_create_from_plist_with_string_cache`, then SIGILL in `_sigtramp`; the kernel then panics
(`thread_invoke: preemption_level 20`, page fault CR2 0x14 at ffffff8000af8e7b, recursive panics). So with more than one cpu the first failure here is in m27aot translated code running in parallel
(a race or missing memory ordering in the AOT output, or a threading bug in the translator), not in the kernel's idle path. The earlier "all cpus idle in `_machine_idle`" hang may be a different
symptom of the same lost wakeup or of a crashed daemon. Next: run the same plist parse with `m27aot` single threaded vs multi cpu, check atomics/fences in the aot code generator, resolve ffffff8000af8e7b.

**F. Not verified at all:** login window with `anfb` in QEMU, anything on the real HD 4600, GbE or HDA on the Dell, Wi-Fi and Bluetooth, shutdown and
system sleep, AMD hardware.

**G. Open AMD items (audit 2026-12-12, nothing hard-blocks AMD, none verified on hardware).**
1. HDA snoop/TC: `AnathemaHDA.cpp` writes the traffic class and no-snoop bits (config 0x44, 0x78) only when the controller is vendor 8086. AMD controllers (1022:1457, 1022:15e3) get no such setup. Check what AMD/ATI controllers need for coherent DMA (spec from a Linux reference read, written in your own words) before the first Ryzen boot.
2. ACPI platform: `anacpi.h` caps I/O APIC global system interrupts at 0x30. AMD boards may expose more inputs. Count them on a B550 MADT and raise the cap if needed.
3. USB map: xboot reads `_UPC`/`_PLD` only for controllers on the first MCFG bus (`crates/anathema-xboot/src/main.rs` near line 1572). Controllers on other buses skip the connectable/visible filters. Fine on the Dell, check on B550.
Fixed already: `AnathemaHDA` now skips GPU HDMI audio functions (vendors 10de and 1002) so it only binds onboard HDA (b83ab44).

## 7. WIP in this commit

`tools/m27/kext/AnathemaAccel/AnathemaGA.cpp`, committed as WIP, built with 0 errors but NEVER exercised at run time:
1. changed-rows scanout copy: `AnaScanout` gained `shadowMD`, `shadow`, `shadowValid`. `dp_performTransaction` keeps a shadow copy of the plane,
   compares 256 byte chunks with memcmp, writes only changed chunks to VRAM and the shadow, and logs average present time and KB written every 300 frames.
2. `anvbl` boot arg (default 1): `anvbl=0` disables the software VBL timer in `dp_init`. Useful for the SMP hunt.
Because QEMU never reaches `dp_performTransaction`, test it on the Dell (look for the 300-frame log lines) before trusting it. If it misbehaves, revert it.

## 8. What core-cli expects from you for the Dell image

One native Dell boot with everything: AnathemaUSBMap, AnathemaGbE, AnathemaHDA, AnathemaFB (plus their support pieces), cpus=1, no autologin.
core-cli rebuilds its loader from main's xboot after merging main. Coordinate KC contents with core-cli, answer follow-ups (shim kext copies), then
ask the coordinator (session `local_d56b1db0-5725-441e-bd86-d1be08831dca`) for the native boot slot. aiyan power-cycles the Dell. After the boot,
bring back `report.txt`, `kernel-prev.log`, `boot.log`, `acpi/*.aml` from the ESP.

## 9. Prioritized next steps

1. Get the four kexts plus shims into core-cli's Dell image, run ONE native Dell boot (through the coordinator), bring back logs, answer A (usb2 vs >15)
   and see whether GbE, HDA and FB attach on I217-LM, 8c20 and HD 4600.
2. From the Dell logs: fix whichever driver failed first (GbE PCH paths, HDA codec and pins, FB on Gen7.5).
3. Verify in QEMU the login window with `anfb` set, then decide the default `anfb` value.
4. Check write-combining of WindowServer's framebuffer mapping, then exercise the WIP scanout copy on the Dell.
5. SMP hunt with lldb over the QEMU gdbstub (section 6E), then raise `cpus` on the Dell.
6. AMD: audit the ACPI platform, USB map and HDA for Intel assumptions, plan the first rift Ryzen 5 5500 / B550 boot.
7. First-sound latency, Wi-Fi stage 2, laptop drivers, HDMI audio.

No tokens or passwords belong in this file. SSH keys and the Debian box access live in aiyan's `~/.ssh/config` (`debian-lan`), the hub token in the
anathema MCP configuration.
