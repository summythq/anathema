#!/usr/bin/env python3
"""Generate low-level stereo channel and bass checks (16-bit PCM WAV)."""
import math
import pathlib
import struct
import sys
import wave

RATE = 48000
TONE = RATE
GAP = RATE // 2
FLOOR = 0.04  # approximately -28 dBFS peak
RAMP = RATE // 50

def write(path, segments):
    with wave.open(str(path), "wb") as out:
        out.setparams((2, 2, RATE, 0, "NONE", "not compressed"))
        data = bytearray()
        for frequency, left, right in segments:
            length = TONE if frequency else GAP
            for i in range(length):
                ramp = min(i / RAMP, (length - 1 - i) / RAMP, 1)
                value = round(32767 * FLOOR * ramp * math.sin(math.tau * frequency * i / RATE))
                data.extend(struct.pack("<hh", value * left, value * right))
        out.writeframes(data)

def generate(directory):
    # Exclusive destination creation avoids overwriting any recordings.
    directory.mkdir()
    gap = (0, 0, 0)
    write(directory / "01-left-then-right.wav",
          [gap, (500, 1, 0), gap, (500, 0, 1), gap])
    write(directory / "02-reference-then-bass.wav",
          [gap, (500, 1, 1), gap, (125, 1, 1), gap, (180, 1, 1), gap])

if __name__ == "__main__":
    generate(pathlib.Path(sys.argv[1]))
