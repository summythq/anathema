# Zenbook S16: touchpad and touchscreen boot arguments

For the ASUS Zenbook S16 (UM5606WA). Both are in `AnathemaI2CHID`; build it with
`bash tools/m27/kext/portable/build.sh tools/m27/kext/AnathemaI2CHID`. No firmware is needed for them.

| Argument | Used in the test image | What it does |
|---|---|---|
| `anpadpoll=1` | yes | polls the touchpad instead of waiting for its interrupt |
| `anpadgesture=2` | yes | the fingers go to macOS's own trackpad driver. `0` or absent: a mouse |
| `anpadgate=0` | no | reads the pad on every tick, not only when its interrupt pin is low |
| `anpadscale=1..8` | `3` | mouse mode: pad units per step, 2 by default, higher is slower |
| `anpadsmooth=1..6` | `1` | mouse mode: parts a movement is sent in, 1 by default |
| `antouch=3` | yes | touchscreen, read when its pin is low. Not a working feature yet |
| `ani2ctrace=1` | no | logs how evenly the reports come |
