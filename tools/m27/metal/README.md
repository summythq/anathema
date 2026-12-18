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
the accelerator names it (`MetalPluginName`, set by AnathemaGA only with `anametal`). `+[AnathemaMetalDevice
allocWithZone:]` then decides, and a process that is turned away gets no device, exactly as without the plugin:

- `anametal=1`: only processes that opt in (`ANATHEMA_METAL=1` in their environment, or their name in
  `/Library/Preferences/net.summyt.anathema.metal.plist`, array `Processes`). The desktop's own processes never get it.
- `anametal=2`: every process, except those named in that plist's array `Never` or started with `ANATHEMA_METAL=0`.
- WindowServer, in both modes: only when the GPU display path is on (AnathemaGA has display pipes, which needs
  virtio-gpu and `anaiop`, and CoreDisplay's `useIOP`/`useIOP_onIG` are not set to NO). Otherwise it gets no Metal
  device of ours and composites in software, as before.

Processes that get the device load the implementation (`Contents/Frameworks/libanametal.dylib`: translator, LLVM's
bitcode reader, the Vulkan runtime); the rest stay as light as before. Vulkan is found at run time
(`/Library/Anathema/Vulkan`, the package `tools/m27/virtio3d/build-vulkan.sh` makes); `ANATHEMA_METAL_VK=llvmpipe`
picks lavapipe where both are there.

## Build

    tools/m27/virtio3d/build-vulkan.sh            # the Vulkan package and, for lavapipe, a static LLVM for macOS
    SDK=... LLVM_MACOS=<its OUT>/llvm SPIRV_HEADERS=... VULKAN_HEADERS=... \
      VULKAN_LOADER_DIR=<its OUT>/pkg/Library/Anathema/Vulkan/lib tools/m27/metal/build-macos.sh

Output: `out-macos/AnathemaMetal.bundle` (copy to `/System/Library/Extensions` in the guest) and the test programs.

## Tests

Each harness file's header says how it runs. The AIR fixtures are made in a guest with `fixtures/regen.sh`.

    mtltest -n N CASE.mf      a compute case through Metal, checked against its numpy reference
    rttest                    runtime cases (queues, command buffers, events, shared events, lifetimes, errors)
    r2test                    rendering cases (pipelines, textures, IOSurfaces, depth/stencil, blending, MSAA)
    mtlwin                    a triangle in a CAMetalLayer window
    tests/run.py              the same cases on the host: AIR -> SPIR-V -> spirv-val -> vkrun on a Vulkan device
