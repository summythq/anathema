"""Restrict the two IONDRV PCI matches to VGA controllers on muxless laptops."""
from pathlib import Path
import plistlib
import shutil
import sys


def restrict_to_vga(info):
    if info.get("CFBundleIdentifier") != "com.apple.iokit.IONDRVSupport":
        raise ValueError("expected IONDRVSupport")
    matches = [p for p in info["IOKitPersonalities"].values()
               if p.get("IOClass") == "IONDRVFramebuffer" and p.get("IOProviderClass") == "IOPCIDevice"]
    # KDK 26C60 has one name-based personality and one for the whole display class.
    if (len(matches) != 2 or
            sum(p.get("IOPCIClassMatch") == "0x03000000&0xff000000" for p in matches) != 1 or
            sum("IOPCIClassMatch" not in p and p.get("IONameMatch") == "display" for p in matches) != 1):
        raise ValueError("unexpected IONDRVFramebuffer PCI personalities")
    for p in matches:
        p["IOPCIClassMatch"] = "0x03000000&0xffff0000"


if __name__ == "__main__":
    out, src = map(Path, sys.argv[1:])
    plist = Path("Contents/Info.plist")
    info = plistlib.loads((src / plist).read_bytes())
    restrict_to_vga(info)
    shutil.copytree(src, out)
    (out / plist).write_bytes(plistlib.dumps(info))
