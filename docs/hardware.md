# Hardware compatibility

Use the [progress table](../PROGRESS.md#where-it-stands) for current results. These reports describe individual tests. Check the image, firmware settings and CPU count before comparing two machines.

## How status is judged

Each machine is judged in three stages. A later stage only counts if the earlier ones pass.

| Stage | Question | Passes when |
| --- | --- | --- |
| Loader | Does `anathema-xboot` start and hand over to the kernel? | The loader gets through its setup and the kernel starts printing. |
| Kernel | Does the macOS 27.3 kernel stay up and bring up userspace? | The kernel does not panic or hang, the root mounts and launchd starts. |
| Desktop | Does WindowServer draw a desktop? | A login session reaches the desktop with the Dock and Finder. |

On top of that, each device class (storage, USB, network, graphics, audio, Wi-Fi) gets its own row in the [device section](#devices), because a machine can boot and still have no network.

## Tested machines

| Test | What the tester saw | What remains open |
| --- | --- | --- |
| QEMU/KVM, 27.3 | The single-CPU `full5` run showed Finder, wallpaper, menu bar and Dock icons. | Two and four CPUs failed on `full4`. See the [multi-CPU investigation](../PROGRESS.md#2026-12-13). |
| Dell OptiPlex 9020, i5-4570, HD 4600, 16 GB | After the early `pmap_recycle_page` panic, a later 27.3 image on internal SATA reached password login, desktop and the installer agreement. USB keyboard and mouse worked on the tested ports. | The image used an older root and kext collection, one core and software graphics. Retest with the 27-only image. |
| HP ProDesk 400 G5, Coffee Lake, UHD 630 | [Recovery report #57](https://github.com/summythq/anathema/pull/57) covers USB input, Ethernet, multiple cores and partial Metal. | The 27.3 desktop and installer require separate tests. |
| Ryzen 5 5500, B550, RTX 3050 | An early 27.2 run failed to spawn WindowServer. Later, WindowServer ran for about 90 seconds before exiting. The RTX 3050 test also logged a framebuffer registration failure (hub #534). | A desktop on the current 27-only image remains unverified. |

## Devices

### SATA (AHCI and RAID mode)

The Dell exposed its Intel SATA controller in RAID mode (`8086:2822`). The [AHCI override](../tools/m27/r273/pipeline/gen_ahci_override.py) adds specific Intel IDs. That result does not establish support for arbitrary RAID controllers or arrays.

### USB (xHCI)

The Dell controller (`8086:8c31`) logged a 15-port limit. Try another physical port and record which ones work. Check whether the image includes [AnathemaUSBMap](../tools/m27/kext/AnathemaUSBMap/) before comparing logs.

### Ethernet

[AnathemaGbE](../tools/m27/kext/AnathemaGbE/) targets Intel controllers including the I217 family. The older Dell image lacked that driver. The HP and QEMU network results cannot establish that the Dell's I217-LM works.

### Graphics

The Dell used the firmware framebuffer with software compositing. Seeing the desktop or a moving cursor does not establish Metal acceleration. Report the GPU model, active output and any acceleration test separately. See the [iGPU notes](../tools/m27/drivers/IGPU.md).

### Audio (HDA)

[AnathemaHDA](../tools/m27/kext/AnathemaHDA/README.md) provides controller and codec code. A stick has it only when built with `M27_HDA=1`. It plays and records on a QEMU model of the Realtek ALC1220 and has not run on a real board yet. Record the output jack, codec and whether you heard audio. A controller appearing in the device tree is only the first step.

### Wi-Fi and Bluetooth

[Wi-Fi development](../tools/m27/drivers/WIFI.md) is underway. The reports above establish neither Wi-Fi connectivity nor Bluetooth pairing.

### CPU

Both step 70 scripts set `cpus=1`. Record the boot arguments as well as the virtual CPU count. A VM configured with four CPUs can still run the guest on one.

## Reporting your hardware

Two Discord forum channels exist, for different purposes:

* **`#hardware-support`**: ask for help, for example when your stick does not boot or you are not sure what you are seeing.
* **`#hardware-reports`**: structured reports of how a machine did. Use the button in that forum, which files a GitHub issue for you.

Run `cargo run -p anathema-test -- hwinfo` on the host for a starting hardware summary. Add the following details.

* System model, firmware version, CPU, RAM, GPU, storage controller mode and USB ports used.
* Commit or image name, build path, boot arguments and last visible milestone. Include a photo for hangs.
* A reviewed [boot report](boot-report.md) if available. Enable `\anathema\xreport` before the test. After a warm reset, start the loader again to save the previous run to `\anathema\report.txt`. Keep the unfiltered `kernel-prev.log` private.

Do not attach Apple files or screenshots that show serial numbers.
