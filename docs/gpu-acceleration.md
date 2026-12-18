# GPU acceleration in QEMU: Vulkan and Metal on the host's GPU

A macOS 27.3 guest in QEMU can use the host's graphics card: Vulkan through virtio-gpu 3D and Mesa's Venus driver,
and a Metal device of our own on top of that Vulkan. WindowServer can composite with that Metal device, and its
frames are shown in place from the guest's own memory. The 3D side, the Metal device and the GPU display path are
opt-in (the switches below). What is not: with AnathemaFB on the stick (`anfb`), a virtio-gpu device (only VMs have
one) is driven by AnathemaFB's virtio-gpu backend as a display, and AnathemaGA attaches to it; QEMU's std VGA and real
PCs keep their display drivers, except that AnathemaGA no longer offers display pipes there (see "Seen working").

## The stack

```
 macOS app / WindowServer
        |  Metal API
 Metal.framework (Apple's)  -- loads the plugin AnathemaGA names (MetalPluginName) when anametal is set
 Metal layer (tools/m27/metal: AIR -> SPIR-V, Metal objects -> Vulkan objects; MIT, clean-room)
        |
 Vulkan loader (Khronos) + Venus (Mesa: the host's GPU)  or  lavapipe (Mesa: the processor)
        |  tools/m27/virtio3d (Mesa patches, build-vulkan.sh)
 AnathemaVirtGPU user client  -- AnathemaFB's virtio-gpu backend (VIRGL, contexts, blobs, fences)
        |
 QEMU virtio-vga-gl,venus=on,blob=on,hostmem=  ->  virglrenderer on the host  ->  the host's Vulkan driver

 Display: WindowServer -> CoreDisplay -> IOPresentment -> AnathemaGA's display pipe (anaiop)
          -> AnathemaFB: the IOSurface's own pages scanned out as a guest blob (or copied where the host cannot)
```

| Part | Where | Switch |
|---|---|---|
| virtio-gpu display | `tools/m27/kext/AnathemaFB` (`hw_virtio.cpp`) | `anfb` (stick: `M27_FB=1`) |
| 3D user client (AnathemaVirtGPU) | `tools/m27/kext/AnathemaFB` (`virtgpu3d.cpp`) | `anvgpu3d=1` (stick: `M27_VULKAN=venus`) |
| Vulkan (Venus, lavapipe, loader, tests) | `tools/m27/virtio3d` | the package in the system disk |
| Display pipe for IOPresentment, in-place flips | `tools/m27/kext/AnathemaAccel/AnathemaGA.cpp`, AnathemaFB | `anametal=1|2` + `anaiop=1`, virtio-gpu only |
| Metal device | `tools/m27/metal` | `anametal=1|2`, the bundle in the system disk |
| Direct scanout, guest-blob flips | AnathemaFB | `anfb_scanout=1`, `anfb_guestblob=1` (Anthem passes them through fw_cfg, see #285) |

## Turning it on

**Stick** (`tools/m27/r273/pipeline/70-stick-portable.sh`): `M27_VULKAN=venus` builds AnathemaFB in with `anfb=1
anvgpu3d=1` (any other value than `venus` or `all` stops the build);
`M27_GPU_ACCEL=1` adds `anametal=1 anaiop=1` (`M27_ANAMETAL=2` gives every app the Metal device, not only WindowServer
and the apps that opt in).

**System disk.** The GPU display path needs four things in the image that the release pipeline does not do today.
These are proposals for anathema-core's payload and root-apply steps, behind one opt-in switch; none of them is
applied by default:

1. Leave out fix40 (`CoreDisplay::UseIOPresentment()` -> false): 26C62 main cache file offset 127225696, keep `803d16`.
2. Leave out fix39 (`useIOP=NO`, `useIOP_onIG=NO` in `/Library/Preferences/com.apple.CoreDisplay`).
3. The CoreDisplay vendor byte patch: CoreDisplay classifies framebuffers by class name and keeps IOPresentment off
   for an unknown vendor. Rather than naming our classes after a GPU maker, one byte in the classifier turns the
   unknown answer into the integrated-GPU one. 26C62 main cache (`System/Library/dyld/dyld_shared_cache_x86_64`) file
   offset 128084084, `01` -> `02`, checked against the context `48 83 f8 ff 0f 94 c0 b9 [01] 00 00 00 41 bf 08 00 00
   00 44 0f 44 f9` (unique in the file). Like every cache patch, it changes Apple's code and the cache is signed again
   ad hoc (the page hashes of the touched pages). **It relaxes a security check**: the patched cache no longer
   carries Apple's signature.
4. The Vulkan package (`build-vulkan.sh`, unpacked at `/`, root-owned) and `AnathemaMetal.bundle` in
   `/System/Library/Extensions`.

Without 1-3 the Metal device still works for apps; WindowServer then composites in software and gets no Metal device
from us (the gate checks for display pipes and for the CoreDisplay preferences).

**Host**: QEMU with virglrenderer built with Venus (Anthem's `gpu=virtio-3d`, which also passes the fw_cfg switches).

## Security notes

- AnathemaVirtGPU is the guest-to-host boundary: command streams sent to it are parsed by the host's renderer. It
  exists only with `anvgpu3d=1`, and only root, WindowServer's user and the console user may open it. Each connection
  is its own context with its own handles and caps (host blobs 16 GiB), torn down when the task dies; the limits are in
  `tools/m27/virtio3d/README.md`.
- Host-visible ranges a task could keep a reference to are held back until the kernel has checked them; zero-copy
  display relaxes how long (three exact reference counts 100 ms apart), see the same README. `anvgpustrict=1` never
  reuses them.
- The CoreDisplay vendor patch (above) is a change to Apple's signed code.
- The Metal device is loaded only into processes the gate lets through (`tools/m27/metal/README.md`).

## Seen working (26C62, QEMU 11.1 with virglrenderer 1.3.0 and Venus, NVIDIA RTX 5060 Ti host, 4 vCPU, 4 GiB)

- `gpu=virtio-3d`, `anfb=1 anvgpu3d=1`, the release system disk: desktop on AnathemaFB; Software compositor; `anvgpu-test`
  PASS; `vulkaninfo` lists "Virtio-GPU Venus (NVIDIA GeForce RTX 5060 Ti)" and llvmpipe; the offscreen render's
  checksum equals the host driver's; SAXPY exact, FMA 21.5 TFLOPS; two vktri cube windows at 50-67 fps.
- The same with `anametal=2 anaiop=1` and a system disk changed as above (1-4): "Metal compositor activated" in
  WindowServer; the display pipe flips WindowServer's IOSurfaces in place (about 25 a second on a quiet desktop,
  0.8 ms from transaction to completion); System Information shows "Metal: Supported"; vktri and a CAMetalLayer
  triangle (mtlwin) side by side; mtltest 39/39 on Venus and on lavapipe, rttest all, r2test 42/42.
- `anaiop` off: "no Metal device for WindowServer: GPU display path off", Software compositor, apps keep Metal.
- A stick built with `M27_GPU_ACCEL=1` (`anametal=1 anaiop=1`): WindowServer gets the device (Metal compositor), the
  desktop's own processes and apps that did not opt in get none, `ANATHEMA_METAL=1 mtltest` gets it and passes.
- `gpu=std` with the same kexts and no GPU boot-args, with and without AnathemaFB (`anfb=5`): desktop as before,
  IONDRVFramebuffer or AnathemaFB's bochs backend, no display pipes, no Metal plugin named.
- Plain `virtio-vga` and `virtio-vga-gl` (Venus offered by the host), AnathemaFB with `anfb=5` as release sticks have
  it, no other switches: AnathemaFB drives the display, VIRGL is not negotiated and no AnathemaVirtGPU service exists,
  AnathemaGA attaches without display pipes or a Metal plugin, Software compositor, desktop as before.
- `anvgpustrict=1`: held-back host-visible ranges stay held back (anvgpu-remap-test), Vulkan windows still draw.
- Main differs from these sticks on std VGA in one way: AnathemaGA there no longer offers display pipes
  (IOAccelDisplayPipeCapabilities); IOPresentment is off on release disks anyway (fix39/fix40), and the desktop is the
  same with and without AnathemaFB.

## Known limits

- Real GPUs on real PCs: not covered. Without virtio-gpu the same Vulkan and Metal layers run on lavapipe, but
  AnathemaGA names no Metal device outside virtio-gpu yet.
- If the host's graphics process dies, the guest's display stops on its last picture.
