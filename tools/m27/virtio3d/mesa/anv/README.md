# Mesa's Intel Vulkan driver (ANV) on AnathemaXe

**Experimental.** ANV talks to Linux's xe kernel driver. The patch here keeps ANV as it is and adds a layer that answers
those calls from AnathemaXe, our kernel driver for Xe-LP graphics (in anathema-drivers, `AnathemaXe`), through its
AnathemaGPU user client. It also makes the parts of Mesa that ANV needs compile for macOS.

It ran on one machine: an HP 14 inch laptop with an Intel Core 3 100U (graphics `8086:a7ad`), macOS 27.3, under
AnathemaMetal. No other chip was tried.

- `0001-anv-over-anathemaxe-for-macos.patch`: for Mesa 27.0.0-devel, commit `103bc1356299`. The layer itself is
  `src/intel/common/anathema/intel_anathema.c`; `AnathemaGPU.h` beside it is a copy of the drivers' own header.
- `build-anv.sh DIR`: fetches that commit, applies the patch and cross-builds `libvulkan_intel.dylib` on Linux

The library isn't signed and isn't in any image or installer. To try it: sign it, put it in
`/Library/Anathema/Vulkan/lib`, and give it a Vulkan manifest beside the other drivers' (`icd.d`).

Not there: video, ray tracing, sharing memory with other programs, and Vulkan's sparse memory.
