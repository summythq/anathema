# virtio-gpu 3D in macOS guests

A macOS 27 guest on QEMU's `virtio-vga-gl` / `virtio-gpu-gl-pci` with `venus=on` can use the host's GPU: AnathemaFB's
virtio-gpu backend speaks the device's 3D commands and offers them to user space through the `AnathemaVirtGPU` user
client, which gives a guest driver what Linux's virtgpu DRM interface gives Mesa. This folder has the tests for that
user client. Nothing here changes std VGA, Intel or any machine without a virtio-gpu device, and the 3D side is off
unless the boot-arg `anvgpu3d=1` turns it on.

| Part | Where | Licence |
|---|---|---|
| Kernel: virtio-gpu 2D (several outputs, blob scanouts, a change-only refresh, the cursor plane) and 3D (VIRGL, CONTEXT_INIT, blobs, the host-visible region, fences) and the user client | `tools/m27/kext/AnathemaFB/hw_virtio.cpp`, `virtgpu3d.cpp`, `virtio_gpu.h` | MIT |
| The user client's interface (selectors, structures, inline wrappers) | `tools/m27/kext/AnathemaFB/AnathemaVirtGPU.h` | MIT |
| Tests | `anvgpu-test.c` (the user client), `anvgpu-remap-test.c`, `anvgpu-ring-test.c`, `anvgpu-stat.c` | MIT |

## Host side

The step-1 QEMU: QEMU with `--enable-virglrenderer --enable-opengl`, virglrenderer 1.3.0 with `-Dvenus=true`
(and its plain queue-sync fence fix for NVIDIA). Device line:

    -object memory-backend-memfd,id=mem,size=...,share=on -machine q35,memory-backend=mem
    -device virtio-vga-gl,blob=true,venus=on,hostmem=4G -display egl-headless,rendernode=/dev/dri/renderD128

and `VK_DRIVER_FILES` in QEMU's environment to pick the host GPU. The stick needs AnathemaFB with `anfb=1 anvgpu3d=1` (`M27_VULKAN=venus`).

## Kernel

With boot-arg `anvgpu3d=1` (off by default: the device is then driven as a display only), AnathemaFB negotiates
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

## Tests

Each file's header has its build line (clang against the SDK, `-I../kext/AnathemaFB`).

    anvgpu-test              user client: capsets, context, blobs, fences, latency, hostile cases, killed clients
    anvgpu-remap-test        a task keeping blob pages after the blob is gone must never see another client's blob
    anvgpu-ring-test [r ms]  a fence on ring r (default 5, no queue behind it) and then one on ring 0, waited for
    anvgpu-stat              the screen flush counters (direct scanouts and copies)
