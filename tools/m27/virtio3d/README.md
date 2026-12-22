# virtio-gpu 3D in macOS guests

A macOS 27 guest on QEMU's `virtio-vga-gl` / `virtio-gpu-gl-pci` with `venus=on` can use the host's GPU: AnathemaFB's
virtio-gpu backend speaks the device's 3D commands and offers them to user space through the `AnathemaVirtGPU` user
client, which gives a guest driver what Linux's virtgpu DRM interface gives Mesa. Mesa's Venus driver, with a backend for
that user client, gives macOS programs Vulkan on the host's GPU (and lavapipe, Mesa's CPU driver, gives every machine
Vulkan on the processor). This folder has the Mesa patches, the build and the tests. Nothing here changes std VGA,
Intel or any machine without a virtio-gpu device. The 3D side is on where the device offers VIRGL; boot-arg `anvgpu3d=0` turns it off.

| Part | Where | Licence |
|---|---|---|
| Kernel: virtio-gpu 2D (several outputs, blob scanouts, a change-only refresh, the cursor plane) and 3D (VIRGL, CONTEXT_INIT, blobs, the host-visible region, fences) and the user client | `tools/m27/kext/AnathemaFB/hw_virtio.cpp`, `virtgpu3d.cpp`, `virtio_gpu.h` | MIT |
| The user client's interface (selectors, structures, inline wrappers) | `tools/m27/kext/AnathemaFB/AnathemaVirtGPU.h` | MIT |
| Venus backend for that user client | `mesa/vn_renderer_anathema.c` | MIT (follows Mesa's `vn_renderer_virtgpu.c`) |
| Patch to Mesa 26.3.1 (59 lines) | `mesa/0001-venus-anathema-backend-for-macos.patch` | MIT |
| Patch: window surfaces without Metal (Mesa's Metal WSI presents through IOSurfaces; Venus WSI on macOS) | `mesa/0002-wsi-metal-surface-without-metal.patch` | MIT |
| Build of Mesa (Venus and lavapipe), LLVM for lavapipe, the Khronos loader and vulkaninfo on Linux | `build-vulkan.sh` | MIT (fetches Mesa: MIT; LLVM: Apache-2.0 WITH LLVM-exception; loader, tools, headers: Apache-2.0) |
| Patch: zero-copy present (the swapchain's host-visible buffer is the IOSurface WindowServer composites; `MESA_WSI_METAL_ZERO_COPY=0` for the copy) and direct scanout of a full-screen window (`MESA_WSI_METAL_SCANOUT=1`, off by default) | `mesa/0005-*` | MIT |
| Patches: ICD exports on darwin (from the Metal layer's lavapipe build), device-select layer without libdrm | `mesa/0003-*`, `mesa/0004-*` | MIT |
| Tests | `anvgpu-test.c` (the user client), `anvgpu-remap-test.c`, `anvgpu-ring-test.c`, `anvgpu-stat.c`; Vulkan: `vktest/` (compute, offscreen render with a checksum, transfers), `vktri/` (a spinning triangle or cube in windows: resize, minimize, several windows, MVK) | MIT |

## Host side

The step-1 QEMU: QEMU with `--enable-virglrenderer --enable-opengl`, virglrenderer 1.3.0 with `-Dvenus=true`
(and its plain queue-sync fence fix for NVIDIA). Device line:

    -object memory-backend-memfd,id=mem,size=...,share=on -machine q35,memory-backend=mem
    -device virtio-vga-gl,blob=true,venus=on,hostmem=4G -display egl-headless,rendernode=/dev/dri/renderD128

and `VK_DRIVER_FILES` in QEMU's environment to pick the host GPU. The stick needs AnathemaFB (it takes a virtio-gpu without `anfb`; `anfb=0` turns it off) (3D needs no boot-arg; `M27_VULKAN=venus`).

## Kernel

Unless boot-arg `anvgpu3d=0` (the device is then driven as a display only), AnathemaFB negotiates
VIRGL and CONTEXT_INIT where offered, reads the
capsets, finds the host-visible region (shared memory capability, id 1) and publishes `AnathemaVirtGPU` under output
0's framebuffer. One connection to it is what a DRM file is on Linux: one context (capset and up to 64 rings),
its own blob handles and sync objects, all torn down when it closes or its task dies.

- **Queue.** 256 descriptors, indirect tables for long requests (each request holds at most two), a request page
  pool, completions reaped by an MSI-X interrupt (INTx with the ISR register, or polling, where that is all there is)
  and by waiters on a 2 ms safety deadline.
- **Fences.** Every execbuffer is a fenced SUBMIT_3D on its ring (`FLAG_FENCE | FLAG_INFO_RING_IDX`); the device
  returns it when the host timeline reaches it. Sync objects are 64-bit counters in the kernel (what Venus'
  `vn_renderer_sync` is): a submission names the counters its fence sets, clients wait for any or all of them.
- **Blobs.** HOST3D (Venus' device memory and shmem, blob id 0) are mapped with RESOURCE_MAP_BLOB into the region
  and from there into the client's task with the host's cache mode; GUEST blobs are guest pages handed over as memory
  entries. The kernel unmaps before it destroys.
- **Limits** a client cannot get past: 64 fences in flight per context and 192 in all (the rest of the queue stays
  for the display), command streams up to 256 KiB, 65,536 blobs and syncs per connection, host blobs 16 GiB and 16,384 per
  connection, 1 GiB of guest blobs.

Findings that shaped it:

- macOS has no range for the 64-bit region BAR above 4 GiB: "assigned-addresses" lacks its register (0x20) and has
  a bogus entry for its upper half (0x24: address 0x8, size 4), so `getDeviceMemoryWithRegister` has nothing for it;
  the BAR registers are read instead (the firmware's assignment stands, `info pci` shows the same address).
- `virtio-vga-gl` answers SET_SCANOUT_BLOB for a guest blob with ERR_UNSPEC where plain `virtio-vga,blob=true` takes
  it; the framebuffer then falls back to 2D resources on that device.
- A fence on a ring no Venus queue is bound to makes the host's renderer drop the context ("invalid ring_idx",
  "failed to dispatch context op"): that fence comes back after a stall, but every later fenced request of the
  context stays on the queue, also after CTX_DESTROY (`anvgpu-ring-test`). The fence limits keep a careless client
  from eating the queue; such chains are counted as stranded (`ANVGPU_PARAM_STRANDED`).

**Security notes.** The user client is the guest-to-host boundary: what a client sends in its command streams (up to
256 KiB per call) is parsed by the host's renderer (virglrenderer and Venus), so a guest process that opens it can reach
host code with input of its choosing, as a guest process with a render node can on Linux. Only root, WindowServer's user
(`_windowserver`) and the console user's processes may open it; system daemons running as other users, and users not at
the screen, are refused. A connection's host blobs are capped at 16 GiB and 16,384 in all (the host allocates them), its
guest blobs at 1 GiB, each guest blob's page list must cover the whole blob. Host
blobs are device memory mapped into the client, and xnu cannot take device pages back from a task that made its own
reference to them (`vm_remap`, a memory entry). So a blob's range of the host-visible region is reused only after the
kernel has checked, as the client's mapping goes, that no such reference exists: the mapping loses all access for
good, every map entry over it must still be the blob's object and never shared (xnu marks an entry shared when a
remap or memory entry is made from it), and the object's reference count must be what the mapping alone explains.
A range that fails is held back (`ANVGPU_PARAM_QUARANTINED` counts it). `anvgpu-remap-test` tries remap, memory
entries (also swapped in place), unmapping, fork inheritance and guest blobs against a second client's secret: before
the fix a remapped page read and changed the other client's blob, after it none does, and ordinary use (16 GiB of
blobs through the 4 GiB region, killed clients) loses nothing. Left open: a wiring (UPL) another driver keeps on a
user range of device memory is invisible to the check. Nothing is relaxed in macOS' own checks.

Zero-copy display (Venus' swapchain buffers shown as IOSurfaces) needs those ranges back, so the rule above is relaxed:
a held-back range returns to the free list once the kernel has counted the object's references exactly three times, at
least 100 ms apart. The count is taken from before any task mapped the blob, so a reference kept from an earlier
mapping is never counted as the blob's own. xnu reports one reference less while paging is in progress; everything
that holds paging also holds a reference of its own for that time, and a device pager's object is never a shadow, so
the undercount cannot hide a reference that keeps a mapping. `anvgpu-remap-test`'s `hammer` (faults, msync, copies
and wiring on a kept mapping for 8 s) and `again` (unmap and map again after a vm_remap) cases check this.
A held-back range belongs to the connection by a connection id that is never reused, so it can only go back to blobs of
that same connection. Boot-arg `anvgpustrict=1` trusts none of the reference counting: a held-back range is never
reused until reboot (zero-copy display then runs the region out over time and copies instead).

## Userspace

`build-vulkan.sh` fetches Mesa 26.3.1, LLVM 23.1.5 (for lavapipe), Vulkan-Headers/Loader/Tools 1.4.363 (sha256
pinned), applies the patches, and
cross-builds with LLVM (clang, ld64.lld) against the SDK (`SDK=`, default `${WORK:-~/m27}/sdk/MacOSX.sdk`). Output:
`$OUT/anathema-vulkan-macos-x86_64.tar.gz` (`DRIVERS="venus lavapipe"` by default), unpacked at `/` in the guest:

    /Library/Anathema/Vulkan/lib/{libvulkan_virtio.dylib, libvulkan_lvp.dylib, libVkLayer_MESA_device_select.dylib,
                                  libvulkan.1.dylib}
    /Library/Anathema/Vulkan/bin/{vulkaninfo, vktest, vktri, anvgpu-test}
    /usr/local/share/vulkan/icd.d/anathema_{venus,lvp}_icd.x86_64.json,
    /usr/local/share/vulkan/implicit_layer.d/VkLayer_MESA_device_select.json (lists a GPU before the CPU),
    /usr/local/lib/libvulkan{,.1}.dylib (links)

The package is not in any system disk yet: unpack it at `/` as root (`tar -xpf ... -C /`). lavapipe (`docs/gpu-acceleration.md`, stage 3c) needs no virtio-gpu 3D; its JIT maps code
writable then executable (no `MAP_JIT`): a hardened-runtime app needs `allow-unsigned-executable-memory` on a system
that enforces it.

The Mesa patch: on Darwin, build `vn_renderer_anathema.c` instead of vtest (which needs Linux sockets), link IOKit,
leave the weak entrypoints nothing implements unresolved (`-undefined dynamic_lookup`, as Mesa's KosmicKrisp does)
and dead-strip; `vn_renderer_create` uses the Anathema backend on Apple; VK_EXT_map_memory_placed and
VK_EXT_physical_device_drm are not offered there. vulkaninfo is built without its Metal surface (AppKit).

**Window surfaces** (patch 0002): `VK_EXT_metal_surface`, `VK_MVK_macos_surface` and `VK_KHR_swapchain`. Venus and
lavapipe cannot render into a CAMetalLayer's drawables (also where the Metal layer gives the system a Metal device),
so each frame is blitted on the GPU to a host-visible
buffer, copied once by the CPU into one of the swapchain's IOSurfaces and set as the layer's contents, which
WindowServer composites. FIFO is paced by a CVDisplayLink, one present per refresh. Formats: BGRA8 (UNORM, SRGB).
Venus presents synchronously on macOS (no async present thread). `MESA_WSI_METAL_IOSURFACE_STATS=1` prints the
time each present spends copying, waiting and committing; `MESA_WSI_METAL_IOSURFACE=0` tries the drawable path instead.
Measured, `docs/gpu-acceleration.md` stage 3b: 72 fps FIFO on a 75 Hz display, 875 fps IMMEDIATE at 640×480, 285 at
1920×927.

Not offered yet: external memory and semaphores (dma-buf, sync files), HDR and 10-bit swapchain formats.

## Tests

Each file's header has its build line (clang against the SDK, `-I../kext/AnathemaFB`).

    anvgpu-test              user client: capsets, context, blobs, fences, latency, hostile cases, killed clients
    anvgpu-remap-test        a task keeping blob pages after the blob is gone must never see another client's blob
    anvgpu-ring-test [r ms]  a fence on ring r (default 5, no queue behind it) and then one on ring 0, waited for
    anvgpu-stat              the screen flush counters (direct scanouts and copies)
    vulkaninfo --summary     "Virtio-GPU Venus (<host GPU>)"
    vktest compute           SAXPY checked on the CPU, FMA throughput
    vktest render out.ppm    offscreen render: fnv64 196310e4a2128b5c on NVIDIA (same as the host), frame rates
    vktest xfer              mapped-memory and GPU copy speeds
    vktri [--windows N] [--resize] [--minimize] [--mvk] [--present fifo|immediate] [--size WxH] [--still] [--cube]
                             a spinning triangle in windows (run in the user's GUI session:
                             launchctl asuser 501 sudo -u USER /Library/Anathema/Vulkan/bin/vktri)
