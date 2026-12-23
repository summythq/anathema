#!/usr/bin/env python3
"""Reads the boot entries in an OVMF variable file (OVMF_VARS.fd), and puts one in, for the VM tests.

  nvram.py VARS.fd     prints BootNext, BootOrder and every Boot#### with its label and file
"""
import struct
import sys
import uuid
from pathlib import Path

GLOBAL = uuid.UUID("8be4df61-93ca-11d2-aa0d-00e098032b8c").bytes_le
AUTH_STORE = uuid.UUID("aaf32c78-947b-439a-a180-2e144ec37792").bytes_le
HEAD = struct.Struct("<HBBIQ16sIII16s")


def _walk(b):
    """Every variable: (offset, state, attributes, vendor, name, data), and the place where the next one goes."""
    store = struct.unpack_from("<H", b, 48)[0]
    if b[40:44] != b"_FVH" or b[store:store + 16] != AUTH_STORE:
        raise ValueError("not an OVMF variable file")
    end = store + struct.unpack_from("<I", b, store + 16)[0]
    at, out = store + 28, []
    while at + HEAD.size <= end:
        magic, state, _, attrs, _, _, _, nlen, dlen, vendor = HEAD.unpack_from(b, at)
        if magic != 0x55AA:
            break
        n = at + HEAD.size
        out.append((at, state, attrs, vendor, b[n:n + nlen].decode("utf-16-le").rstrip("\0"), bytes(b[n + nlen:n + nlen + dlen])))
        at = (n + nlen + dlen + 3) & ~3
    return out, at, end


def variables(path):
    """The global variables that count now: {name: data}."""
    found = {}
    for _, state, _, vendor, name, data in _walk(Path(path).read_bytes())[0]:
        # 0x3F: valid; 0x3E: being replaced, and still the one that counts when there is no newer one
        if vendor == GLOBAL and (state == 0x3F or state == 0x3E and name not in found):
            found[name] = data
    return found


def add(path, name, data, attrs=7):
    b = bytearray(Path(path).read_bytes())
    vars_, at, end = _walk(b)
    for off, state, _, vendor, n, _ in vars_:
        if vendor == GLOBAL and n == name and state in (0x3F, 0x3E):
            b[off + 2] = 0x3C  # deleted
    raw = name.encode("utf-16-le") + b"\0\0"
    v = HEAD.pack(0x55AA, 0x3F, 0, attrs, 0, bytes(16), 0, len(raw), len(data), GLOBAL) + raw + data
    if at + len(v) > end:
        raise ValueError("the variable file is full")
    b[at:at + len(v)] = v
    Path(path).write_bytes(b)


def load_option(label, number, first, last, unique, file):
    """An entry for a file on a GPT partition, as an operating system writes it for itself. `unique` as in the table."""
    name = file.encode("utf-16-le") + b"\0\0"
    nodes = struct.pack("<BBHIQQ16sBB", 4, 1, 42, number, first, last - first + 1, unique, 2, 2) + struct.pack("<BBH", 4, 4, 4 + len(name)) + name + b"\x7f\xff\x04\0"
    return struct.pack("<IH", 1, len(nodes)) + label.encode("utf-16-le") + b"\0\0" + nodes


def entries(path):
    """{"next": number or None, "order": [numbers], "entries": {number: {"label", "file", "partition"}}}"""
    v = variables(path)
    nums = lambda n: [x[0] for x in struct.iter_unpack("<H", v.get(n, b""))]
    out = {"next": (nums("BootNext") or [None])[0], "order": nums("BootOrder"), "entries": {}}
    for name, d in v.items():
        if len(name) != 8 or not name.startswith("Boot") or any(c not in "0123456789ABCDEF" for c in name[4:]):
            continue
        size, at = struct.unpack_from("<H", d, 4)[0], 6
        while d[at:at + 2] != b"\0\0":
            at += 2
        e = {"label": d[6:at].decode("utf-16-le"), "file": None, "partition": None}
        i, end = at + 2, at + 2 + size
        while i + 4 <= end:
            kind, sub, n = struct.unpack_from("<BBH", d, i)
            if n < 4 or kind == 0x7F:
                break
            if (kind, sub) == (4, 1):
                e["partition"] = str(uuid.UUID(bytes_le=bytes(d[i + 24:i + 40])))
            if (kind, sub) == (4, 4):
                e["file"] = d[i + 4:i + n].decode("utf-16-le").rstrip("\0")
            i += n
        out["entries"][int(name[4:], 16)] = e
    return out


if __name__ == "__main__":
    e = entries(sys.argv[1])
    print("BootNext", e["next"], " BootOrder", [f"{n:04X}" for n in e["order"]])
    for n, x in sorted(e["entries"].items()):
        print(f"Boot{n:04X}", x["label"], x["partition"] or "", x["file"] or "")
