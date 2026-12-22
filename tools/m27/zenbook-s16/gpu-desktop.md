# Zenbook S16: GPU desktop boot arguments

For the ASUS Zenbook S16 (UM5606WA, Radeon 880M). `build-gpu-desktop.sh` builds the two kexts. The desktop also needs the Radeon
driver, the Metal bundle and the boot job in `../gpu-desktop`.

| Argument | Used in the test image | What it does |
|---|---|---|
| `anfb=1 anfbgop=1` | yes | `AnathemaFB` takes over the screen the firmware set up |
| `anametal=1` | yes | `AnathemaAccel` attaches to the Radeon; without it it does not |
| `anaiop=1` | yes | adds the display pipes WindowServer presents through |
| `radeonpresent=1` | yes | the GPU copies the frames to the panel; without it the processor does, much slower |
| `anfbmm=<w>x<h>` | no | the panel's size in millimetres, for double-density sizes |
