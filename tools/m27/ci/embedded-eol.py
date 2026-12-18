"""Fail if a file that gets embedded in a binary (include_str!/include_bytes!) holds a CR byte in this checkout.

The core writes many of these into the macOS volume byte for byte, so a CRLF checkout changes the image.
Files with a NUL byte are binary and are left alone.
"""
import pathlib
import re
import subprocess
import sys

root = pathlib.Path(__file__).resolve().parents[3]
sources = subprocess.check_output(["git", "-C", str(root), "ls-files", "*.rs"], text=True).split()
found, bad = 0, []
for source in sources:
    path = root / source
    for name in re.findall(r'include_(?:str|bytes)!\s*\(\s*"([^"]+)"', path.read_text(encoding="utf-8")):
        target = (path.parent / name).resolve()
        data = target.read_bytes()
        found += 1
        if b"\0" not in data and b"\r" in data:
            bad.append(f"{target.relative_to(root).as_posix()} (embedded by {source})")
if not found:
    sys.exit("no embedded files found: the pattern is out of date")
if bad:
    sys.exit("CR bytes in embedded files (see .gitattributes):\n  " + "\n  ".join(sorted(set(bad))))
print(f"{found} embedded files, no CR bytes")
