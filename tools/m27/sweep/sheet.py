#!/usr/bin/env python3
"""Contact sheet of screenshots, three across (needs ffmpeg).  sheet.py OUT.png NAME..."""
import subprocess, sys
import vm

out, names = sys.argv[1], sys.argv[2:]
cols = 3 if len(names) > 4 else 2
W, H = (520, 325) if cols == 3 else (800, 500)
cells = (len(names) + cols - 1) // cols * cols
args, filt, layout = [], "", []
for i in range(cells):
    args += ["-i", str(vm.SHOTS / f"{names[min(i, len(names) - 1)]}.png")]
    filt += f"[{i}:v]scale={W}:{H},pad={W + 4}:{H + 4}:0:0:red[a{i}];"
    layout.append(f"{(i % cols) * (W + 4)}_{(i // cols) * (H + 4)}")
filt += "".join(f"[a{i}]" for i in range(cells)) + f"xstack=inputs={cells}:layout={'|'.join(layout)}"
subprocess.run(["ffmpeg", "-y", "-v", "error", *args, "-filter_complex", filt, "-frames:v", "1", str(vm.W / out)], check=True)
