# Hardware compatibility

This page lists the machines Anathema has been tried on and what each class of device does under macOS 27.3. It is short because very little has been tested on real hardware so far. If you try it on your PC, please [report the result](#reporting-your-hardware).

Anathema is research software. "Works" here means "observed working in a test", not "supported".

## How status is judged

Each machine is judged in three stages. A later stage only counts if the earlier ones pass.

| Stage | Question | Passes when |
| --- | --- | --- |
| Loader | Does `anathema-xboot` start and hand over to the kernel? | The loader gets through its setup and the kernel starts printing. |
| Kernel | Does the macOS 27.3 kernel stay up and bring up userspace? | The kernel does not panic or hang, the root mounts and launchd starts. |
| Desktop | Does WindowServer draw a desktop? | A login session reaches the desktop with the Dock and Finder. |

On top of that, each device class (storage, USB, network, graphics, audio, Wi-Fi) gets its own row in the [device section](#devices), because a machine can boot and still have no network.

## Tested machines

| Machine | Loader | Kernel | Desktop | Notes |
| --- | --- | --- | --- | --- |
| QEMU/KVM on a Haswell host | OK | OK | OK (27.3) | Boots to the desktop with a Dock, Finder, wallpaper and the full menu bar. Also boots at 2 and 4 cores. This is the reference setup. |
| Dell OptiPlex 9020 (Core i5-4570, HD 4600, I217-LM Ethernet, SATA in RAID mode, 16 GB, AMI UEFI) | OK (27.3) | Panics after about 32 s | Not reached | The loader first froze because it read AMD-only MSRs on an Intel CPU, fixed. The kernel then panics with `pmap_recycle_page: page ... is referenced` (from `vm_free_delayed_pages`): pages above 8 GB are freed late, and one near the top of RAM was already mapped. QEMU with 16 GB does not reproduce it. Under investigation. |
| Ryzen 5 5500 + RTX 3050 | OK (27.2) | OK (27.2) | Not reached | On 27.2 the kernel and most daemons came up, but WindowServer did not start (`posix_spawn` failed with `ENOENT`, suspected userspace/kernel build mismatch, never confirmed). Nobody has tried 27.3 on it yet. The loader runs it on one core. |

"OK" for the kernel on the Ryzen means the kernel stayed up and launchd started, as described in the [README](../README.md#where-it-stands).

## Devices

What each class of device does under 27.3, as far as it has been observed. The real-hardware observations come from the OptiPlex test above.

### SATA (AHCI and RAID mode)

Works. Many PC firmwares leave the Intel SATA controller in RAID mode (PCI class 0x0104, for example `8086:2822`). Apple's `AppleAHCIPort` only matches class 0x0106, so no disk would appear. The stick builds an `IntelRAIDModeAHCI` personality override that matches those controllers. On the OptiPlex, with the controller in RAID mode, all ports came up and the stick volume mounted. You do not need to change the SATA mode in the BIOS.

### USB (xHCI)

Works, with caveats. On the OptiPlex (`8086:8c31`) the xHCI configuration thread spun for about 25 seconds during boot (the scheduler fail-safe fired), and the log said "ports limit reached, not creating the remaining 6 ports": the driver creates at most 15 ports. 

### Ethernet

No driver for the Intel Ethernet controllers tried so far (I217-LM, `8086:153a`, was observed on real hardware). There is no network on those machines, and the same is expected for the I219 and most other real NICs. Only QEMU's `virtio-net` has been seen working.

### Graphics

* **Intel iGPU (Haswell and newer):** framebuffer only. There is no Haswell graphics driver in macOS 27. The UEFI boot framebuffer is used, and the desktop is drawn in software.
* **NVIDIA:** framebuffer only. The UEFI framebuffer works on any card that shows a boot screen, but there is no acceleration yet. Accelerated graphics through the NVIDIA driver by NullMoth (RTX 20/30/40/50, separate noncommercial license) is in progress.

### Audio (HDA)

The Intel HD Audio controller shows up (published as `HDEF`), but there is no codec driver, so there is no sound. Only QEMU's `virtio-sound` has been seen working.

### Wi-Fi and Bluetooth

None. Wi-Fi and Bluetooth support has not been started.

### CPU

* **Intel:** Haswell to Cascade Lake in QEMU. On real Intel hardware the loader must not use the AMD-only patches for MSRs (this was the OptiPlex freeze), and `xpatch-amd` must stay in place on that CPU, because without it the kernel stopped before its first CMOS marker.
* **AMD:** the loader detects it and patches CPU identification and timing. One core on the real PC, multiple cores in QEMU.

## Reporting your hardware

Two Discord forum channels exist, for different purposes:

* **`#hardware-support`**: ask for help, for example when your stick does not boot or you are not sure what you are seeing.
* **`#hardware-reports`**: structured reports of how a machine did. Use the button in that forum, which files a GitHub issue for you.

Please include:

* CPU, motherboard or system model, GPU, storage controller mode (AHCI or RAID), RAM size and firmware version.
* What happened: where it stopped, and a photo of the screen if you can.
* The file `\anathema\report.txt` from the stick's EFI partition (the FAT partition on the stick). After a failed boot, the loader writes a report about that run to this file, and it includes the kernel's own log. It survives a warm reset, so you can read it even after booting another OS in between.

Do not attach Apple files or screenshots that show serial numbers.
