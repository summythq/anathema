#!/usr/bin/env python3
"""Puts a kernel, an initramfs and a command line into the installer's EFI stub: one file for USB and for PXE.

    mkefi.py --stub anathema-stub.efi --kernel vmlinuz --initrd initramfs.img --cmdline "..." --out installer.efi
    mkefi.py --set-cmdline "anathema.debug=7000,TOKEN" --in installer.efi --out lab.efi

The second form replaces the command line of a finished file, keeping its kernel and initramfs: that is how a
lab switches the debug port on for a network boot without rebuilding anything. (On a USB stick the same is done
with a line in anathema/cmdline.txt.)

The three become PE sections (.linux, .initrd, .cmdline) that the firmware loads with the program; the stub
(tools/m27/gui/stub) finds them in its own memory. A fourth, .sums, carries a SHA-256 of every block of the kernel
and the initramfs: the stub checks them before it starts anything. No objcopy needed.
"""
import argparse
import hashlib
import struct
import sys

SCN = 0xC0000040  # initialized data, readable and writable (the stub puts a block right that was read wrongly)
BLOCK = 1 << 20  # stub/src/lib.rs has the same


def parse(pe):
    off = struct.unpack_from("<I", pe, 0x3C)[0]
    if pe[off:off + 4] != b"PE\0\0":
        sys.exit("not an EFI program")
    nsec, = struct.unpack_from("<H", pe, off + 6)
    optsz, = struct.unpack_from("<H", pe, off + 20)
    opt = off + 24
    if struct.unpack_from("<H", pe, opt)[0] != 0x20B:
        sys.exit("not a 64-bit EFI program")
    sect_align, file_align = struct.unpack_from("<II", pe, opt + 32)
    table = opt + optsz
    sections = []
    for i in range(nsec):
        h = table + 40 * i
        name = pe[h:h + 8].rstrip(b"\0").decode()
        vsize, vaddr, rsize, raw = struct.unpack_from("<IIII", pe, h + 8)
        sections.append({"name": name, "vsize": vsize, "vaddr": vaddr, "rsize": rsize, "raw": raw, "header": h})
    return {"off": off, "opt": opt, "table": table, "nsec": nsec, "sect_align": sect_align, "file_align": file_align, "sections": sections, "headers_size": struct.unpack_from("<I", pe, opt + 60)[0]}


def up(n, a):
    return (n + a - 1) // a * a


def strip(pe, names):
    """The program without the named sections (they are always the last ones: this tool put them there)."""
    info = parse(pe)
    keep = [s for s in info["sections"] if s["name"] not in names]
    if len(keep) == len(info["sections"]):
        return bytes(pe)
    cut = min(s["raw"] for s in info["sections"] if s["name"] in names)
    out = bytearray(pe[:cut])
    for s in info["sections"]:
        if s["name"] in names:
            out[s["header"]:s["header"] + 40] = bytes(40)
    struct.pack_into("<H", out, info["off"] + 6, len(keep))
    end = max(s["vaddr"] + s["vsize"] for s in keep)
    struct.pack_into("<I", out, info["opt"] + 56, up(end, info["sect_align"]))
    return bytes(out)


def add(pe, parts):
    """`parts` is [(name, bytes)]: appended as sections after the last one."""
    info = parse(pe)
    out = bytearray(pe)
    out += bytes(up(len(out), info["file_align"]) - len(out))
    vaddr = up(max(s["vaddr"] + s["vsize"] for s in info["sections"]), info["sect_align"])
    n = info["nsec"]
    for name, data in parts:
        h = info["table"] + 40 * n
        if h + 40 > info["headers_size"]:
            sys.exit("the stub's header has no room for another section")
        raw = len(out)
        out += data
        out += bytes(up(len(out), info["file_align"]) - len(out))
        struct.pack_into("<8sIIIIIIHHI", out, h, name.encode(), len(data), vaddr, len(out) - raw, raw, 0, 0, 0, 0, SCN)
        vaddr = up(vaddr + len(data), info["sect_align"])
        n += 1
    struct.pack_into("<H", out, info["off"] + 6, n)
    struct.pack_into("<I", out, info["opt"] + 56, vaddr)  # SizeOfImage
    struct.pack_into("<I", out, info["opt"] + 64, 0)  # no checksum
    return bytes(out)


def sums(linux, initrd):
    """The table the stub checks the two against (stub/src/lib.rs)."""
    out = bytearray(b"ANXSUMS1" + struct.pack("<II", BLOCK, 0))
    for data in (linux, initrd):
        out += struct.pack("<Q", len(data))
        for i in range(0, len(data), BLOCK):
            out += hashlib.sha256(data[i:i + BLOCK]).digest()
    return bytes(out)


def build(stub, linux, initrd, cmdline):
    """A finished program from the bare stub. The command line stays last: it is the one that gets replaced."""
    parts = [(".linux", linux), (".initrd", initrd), (".sums", sums(linux, initrd)), (".cmdline", cmdline.strip().encode() + b"\0")]
    return add(strip(stub, {name for name, _ in parts}), parts)


def get(pe, name):
    for s in parse(pe)["sections"]:
        if s["name"] == name:
            return pe[s["raw"]:s["raw"] + s["vsize"]]
    return None


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--stub")
    ap.add_argument("--kernel")
    ap.add_argument("--initrd")
    ap.add_argument("--cmdline", default="")
    ap.add_argument("--in", dest="source")
    ap.add_argument("--set-cmdline")
    ap.add_argument("--add-cmdline", help="append to the file's command line instead of replacing it")
    ap.add_argument("--show", action="store_true", help="print what a finished file carries")
    ap.add_argument("--out")
    a = ap.parse_args()
    if a.source:
        pe = open(a.source, "rb").read()
        old = (get(pe, ".cmdline") or b"").split(b"\0")[0].decode()
        if a.show:
            for s in parse(pe)["sections"]:
                print(f"{s['name']:10} {s['vsize']:>11,} bytes")
            print("command line:", old)
            return
        new = a.set_cmdline if a.set_cmdline is not None else (old + " " + (a.add_cmdline or "")).strip()
        # the command line is the last section: take it off and put the new one on
        pe = add(strip(pe, {".cmdline"}), [(".cmdline", new.encode() + b"\0")])
    else:
        if not (a.stub and a.kernel and a.initrd):
            ap.error("--stub, --kernel and --initrd, or --in")
        pe = build(open(a.stub, "rb").read(), open(a.kernel, "rb").read(), open(a.initrd, "rb").read(), a.cmdline)
    open(a.out, "wb").write(pe)
    print(f"{a.out}: {len(pe):,} bytes; command line: {(get(pe, '.cmdline') or b'').split(bytes(1))[0].decode()}")


if __name__ == "__main__":
    main()
