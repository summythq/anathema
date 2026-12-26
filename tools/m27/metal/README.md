# Metal on Vulkan for macOS guests

A Metal device of our own for macOS 27, written clean-room under the MIT licence: Metal.framework (Apple's) loads
our plugin, which turns Metal objects into Vulkan objects and Metal's shader code (AIR, LLVM bitcode) into SPIR-V. It
runs on whatever Vulkan driver the machine has: Venus (the host's GPU through virtio-gpu 3D, `tools/m27/virtio3d`)
or lavapipe (the processor). Nothing here is used unless the kernel publishes an accelerator that names the plugin
and the boot-arg `anametal` is set.

| Part | Where |
|---|---|
| Translator AIR -> SPIR-V (LLVM 23 C++ API): entry points, metadata, builtins, control flow structurising, memory, textures and samplers, vertex/fragment stages, simd groups, math with our own sequences where drivers are not precise enough | `air2spv/` (`abi.h` is the binding contract between the translator and the runtime) |
| Runtime: `_MTLDevice` subclass, buffers (sub-allocated), textures (IOSurface-backed too), samplers, compute and render pipelines, command queues and buffers, blit/compute/render encoders, events and shared events, reflection, a pipeline cache | `runtime/*.mm` |
| The gate: the bundle's only code, decides per process who gets the device | `runtime/gate.m` |
| Build: the bundle with `libanametal.dylib`, cross-built on Linux with LLVM clang and ld64.lld | `build-macos.sh`; `air2spv/build-linux.sh` for the translator on the host |
| Tests: Metal API conformance (`mtltest`, `rttest`, `r2test`), a window (`mtlwin`), shared events across processes (`sevtest`), native Vulkan baselines (`vkrun`, `vkdraw`, `tests/native`), numpy references (`tests/cases.py`, `gen.py`) | `harness/`, `tests/` |
| Shader fixtures: our MSL; the AIR made from it by Apple's compiler in a VM is local test input and never committed | `fixtures/` |

## Who gets the device

Metal loads `AnathemaMetal.bundle` (in `/System/Library/Extensions`) in every process that asks for a device once
the accelerator names it (`MetalPluginName`). AnathemaGA names it by default wherever the GPU has a working 3D side
(a service with `AnathemaGPU3D` under its PCI device: AnathemaVirtGPU with VIRGL and contexts today), with the
display pipes on as well; `anametal=0` turns both off, `anaiop=0` only the pipes (`kext/AnathemaAccel/metal_policy.h`).
`+[AnathemaMetalDevice allocWithZone:]` then decides, and a process that is turned away gets no device, exactly as
without the plugin:

- no `anametal` (the default): every process, except those named in
  `/Library/Preferences/net.summyt.anathema.metal.plist`, array `Never`, or started with `ANATHEMA_METAL=0`, but only
  when the Vulkan device the layer would draw on is hardware (Venus on a host GPU, NVK, ANV). On a CPU device (the
  host's lavapipe through Venus), or none it can use, every process is turned away and WindowServer tells the kernel
  (AnathemaVirtGPU selector `ANVGPU_METAL_CPU`) to take the plugin and the pipes off for the boot. CoreDisplay opens
  the display pipes before it asks for a Metal device, so that first WindowServer exits once and launchd starts one
  that finds neither: the desktop is composited in software, as with `anametal=0`. Where this bundle is not installed
  at all (the installer's systems, pipeline builds without it), no gate runs: AnathemaGA looks for it when the first
  display-pipe client opens and, without it, takes the plugin and the pipes off itself before WindowServer holds a
  pipe (no restart).
- `anametal=1`: only processes that opt in (`ANATHEMA_METAL=1` in their environment, or their name in that plist's
  array `Processes`), on any Vulkan device, lavapipe included. The desktop's own processes never get it.
  While WindowServer composites with Metal, Activity Monitor gets it unasked: CoreAnimation has it draw its large list
  into a surface of its own then, and without a device that stays empty.
- `anametal=2`: every process, on any Vulkan device, except those named under `Never` or started with `ANATHEMA_METAL=0`.
- WindowServer, in every mode: only when the GPU display path is on (AnathemaGA has display pipes and CoreDisplay's
  `useIOP`/`useIOP_onIG` are not set to NO). Otherwise it gets no Metal device of ours and composites in software.

Processes that get the device load the implementation (`Contents/Frameworks/libanametal.dylib`: translator, LLVM's
bitcode reader, the Vulkan runtime); the rest stay as light as before. Vulkan is found at run time
(`/Library/Anathema/Vulkan`, the package `tools/m27/virtio3d/build-vulkan.sh` makes); `ANATHEMA_METAL_VK=llvmpipe`
picks lavapipe where both are there.

## Build

    tools/m27/virtio3d/build-vulkan.sh            # the Vulkan package and, for lavapipe, a static LLVM for macOS
    SDK=... LLVM_MACOS=<its OUT>/llvm SPIRV_HEADERS=... VULKAN_HEADERS=... \
      VULKAN_LOADER_DIR=<its OUT>/pkg/Library/Anathema/Vulkan/lib tools/m27/metal/build-macos.sh

Output: `out-macos/AnathemaMetal.bundle` (copy to `/System/Library/Extensions` in the guest) and the test programs.

What ships: `tools/m27/metal/assets.sh DIR` runs both and puts `AnathemaMetal.bundle` and
`anathema-vulkan-macos-x86_64.tar.gz` (about 12 MB and 23 MB, licence texts inside) into an assets folder.
`anathema-core build` installs them in every system whose assets have them: the bundle in `/System/Library/Extensions`,
the package at `/` (`/Library/Anathema/Vulkan`, and the loader's manifests in `/usr/local/share/vulkan`, where it looks).
The GUI installer image takes them from its bundle or `tools/m27/gui/image/build.sh --metal DIR`. With a hardware Vulkan
device processes get Metal; on a CPU device or none the gate turns Metal and the display pipes off for the boot
(software desktop). WindowServer composites with Metal only in a `build --gpu` image (IOPresentment on).

## Tests

Each harness file's header says how it runs. The AIR fixtures are made in a guest with `fixtures/regen.sh`.

    mtltest -n N CASE.mf      a compute case through Metal, checked against its numpy reference
    rttest                    runtime cases (queues, command buffers, events, shared events, lifetimes, errors)
    r2test                    rendering cases (pipelines, textures, IOSurfaces, depth/stencil, blending, MSAA)
    mtlwin                    a triangle in a CAMetalLayer window
    tests/run.py              the same cases on the host: AIR -> SPIR-V -> spirv-val -> vkrun on a Vulkan device
