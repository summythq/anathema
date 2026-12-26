# Zenbook S16: Metal build and benchmark

For the ASUS Zenbook S16 (UM5606WA, Radeon 880M). Nothing here needs firmware; the Radeon driver under it does.

Build the bundle with `../metal/build-macos.sh`. Its header lists the inputs; the test image used

    SDK=<full macOS SDK> LLVM_MACOS=<static LLVM 23 for macOS> VULKAN_HEADERS=<Vulkan-Headers 1.4.363>/include \
    OUT=<output> bash tools/m27/metal/build-macos.sh

Boot arguments: `anametal=1 anaiop=1`, with `radeon=vcn radeonapps=1 radeonpresent=1` for the driver.

## The benchmark

`../metal/harness/gpubench.plist` runs `mtlwin`, a 960x600 test window, for 20 seconds at login. Put `mtlwin` in
`/Library/Anathema/gpu-bench/` and the file in `/Library/LaunchAgents/` as `net.summyt.anathema.gpubench.plist`. The numbers go to
`/Library/Logs/anathema-metal.log`, the program's own output to `/tmp/gpu-bench.log`. Remove the file to stop it.
