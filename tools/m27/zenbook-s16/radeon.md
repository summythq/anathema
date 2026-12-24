# Zenbook S16: Radeon 880M build and boot arguments

For the ASUS Zenbook S16 (UM5606WA). `build-radeon.sh OUT` fetches the 12 Strix Point files (pinned, checked by SHA-256)
and builds the kext. Details of every stage are in `../kext/AnathemaRadeon/README.md`.

| Argument | Used in the test image | What it does |
|---|---|---|
| `radeon=vcn` | yes | brings up everything through the video block. `radeon=sdma` stops before it |
| `radeonapps=1` | yes | root, WindowServer and entitled programs may use the GPU. `2` lets every program in, for test boots only |
| `radeonpresent=1` | yes | the copy engine puts the desktop's frames on the panel (needs the display pipe in `AnathemaAccel`) |
| `radeonbl=512` | yes | sets the panel brightness once, 0 to 1024. `follow` follows the slider, `probe` only reads |
| `radeonprobe=off` | yes | keeps the separate read-only probe kext out of the way |
| `an120hz=drr` | in one of two images | leave it off: with the setting in this tree the panel stays black |

The test image also used `pci=0x8000000`. None of these is a default.
