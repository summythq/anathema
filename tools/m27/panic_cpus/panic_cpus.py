#!/usr/bin/env python3
"""Instrument a copy of the #430 xkernel or read a private kernel-prev.log."""
import argparse
import hashlib
from pathlib import Path
import re
import struct

# 26C5056a, Mach-O __TEXT starts at file offset 0, KBASE + 0x200000.
# The portable stick carries the same kernel with the existing csvalid edits.
IMAGES = {
    "1ca826ab553b7a75bc4309705f70131bc29a7fb2f4b720fdfef0687e2bb936da",
    "6eb1a68429c26e249aed0d0f5bbd3a3444221e499a5586bf55b112823f53ee2e",
}
TEXT = 0x200000
CAVE = 0xc4d240
SITES = (
    (0x28fef0, 0xafd18c),  # wait_while_equals32 -> panic
    (0x40afb9, 0x400590),  # debugger signal -> sync_iss_to_iks
    (0x40ab58, 0x203110),  # NMI handler -> timestamp
)


def branch(site, target, opcode=0xe8):
    return struct.pack("<Bi", opcode, target - site - 5)


def assemble():
    import keystone

    src = Path(__file__).with_name("capture.s").read_text(encoding="ascii")
    asm = "\n".join(line.split("#")[0] for line in src.splitlines())
    ks = keystone.Ks(keystone.KS_ARCH_X86, keystone.KS_MODE_64)
    code = bytes(ks.asm(asm, CAVE)[0])
    if CAVE + len(code) > 0xc4d700:
        raise ValueError("capture overlaps loader patches")
    for i, (_, target) in enumerate(SITES):
        pc = CAVE + 10*i
        if code[10*i:10*i+10] != branch(pc, CAVE + 30) + branch(pc + 5, target, 0xe9):
            raise ValueError("unexpected entry layout")
    return code


def instrument(image):
    if hashlib.sha256(image).hexdigest() not in IMAGES:
        raise ValueError("unsupported xkernel, expected the #430 build")
    code = assemble()
    edits = [(CAVE, bytes(len(code)), code)]
    for i, (site, target) in enumerate(SITES):
        edits.append((site, branch(site, target), branch(site, CAVE + 10*i)))
    out = bytearray(image)
    for address, expected, replacement in edits:
        start = address - TEXT
        if image[start:start + len(expected)] != expected:
            raise ValueError(f"unexpected bytes at {address:#x}")
        out[start:start + len(expected)] = replacement
    return out


def checksum(data):
    h = 0x811c9dc5
    for c in data:
        h = ((h ^ c) * 0x1000193) & 0xffffffff
    return h


def decode(log):
    # xboot removes zero bytes, including every unwritten CPU slot.
    start = b"\n== panic / debug buffer ==\n"
    end = b"\n== kprintf (serial) ==\n"
    panic, footer, _ = log.rpartition(start)[2].partition(end)
    pos = panic.find(b"\nPC1W:")
    if pos < 0:
        raise ValueError("no PC1 wait record in panic buffer")
    data = panic[pos:]
    if len(data) > 4096:
        raise ValueError("oversized record")
    rows = {b"W": {}, b"C": {}, b"R": {}}
    errors = [] if footer else ["truncated log"]
    while data:
        data_start = data.startswith(b"\n")
        line, sep, rest = data[1:].partition(b"\n")
        data = rest
        kind = line[3:4]
        count = {b"W": 10, b"C": 5, b"R": 8}.get(kind)
        if (not data_start or not sep or not count or len(line) != 14 + 16*count
                or not re.fullmatch(rb"PC1[WCR]:[0-9a-f]+!", line)
                or checksum(b"\n" + line[:-9]) != int(line[-9:-1], 16)):
            if not rows[b"W"]:
                raise ValueError("damaged wait record")
            errors.append("damaged CPU record")
            continue
        fields = tuple(int(line[i:i+16], 16) for i in range(5, len(line)-9, 16))
        key = fields[0] & 0xffff if kind == b"R" else fields[0]
        if kind == b"W":
            if rows[b"W"]:
                raise ValueError("ambiguous wait records")
        elif key >= 16 or key in rows[kind]:
            raise ValueError("invalid or duplicate CPU")
        rows[kind][key] = fields
    return next(iter(rows[b"W"].values())), rows[b"C"], rows[b"R"], errors


def report(log):
    wait, cpus, replies, errors = decode(log)
    source, addr, word, sample, tid, last, count, now, elapsed, limit = wait
    target = addr - 0x74
    if not 0 <= source < count <= 64 or target <= 0 or (last != 0xffffffff and last >= count):
        raise ValueError("inconsistent wait fields")
    if any(cpu >= count for cpu in cpus.keys() | replies.keys()):
        raise ValueError("CPU outside recorded count")
    print(f"waiter={source} thread={target:#x} tid={tid} word={word:#x} sampled={sample:#x}"
          f" last_cpu={last if last != 0xffffffff else 'unknown'}")
    print(f"now={now} elapsed={elapsed} limit={limit} ticks, CPUs={count}")
    if count > 16:
        print("CPU rows limited to 0..15")
    for cpu in range(min(count, 16)):
        print(f"cpu {cpu:2}", end=" ")
        if cpu in cpus:
            _, active, signals, ast, levels = cpus[cpu]
            print(f"active={active:#x}{' MATCH' if active == target else ''}"
                  f" running={levels >> 32} irq_depth={ast >> 32} preempt={levels & 0xffffffff}"
                  f" signals={signals & 0xffffffff:#x} prior={signals >> 32:#x}"
                  f" ast_bit_pending={bool(signals & 8)}")
        else:
            print("no snapshot")
        if cpu in replies:
            tag, active, rip, flags, sp, bp, ret1, ret2 = replies[cpu]
            print(f"  later vector={(tag >> 16) & 0xffff:#x} active={active:#x}", end=" ")
            if (tag >> 32) & 3:
                print("user mode (registers omitted)")
            else:
                print(f"rip={rip:#x} flags={flags:#x} IF={bool(flags & 0x200)}"
                      f" rsp={sp:#x} rbp={bp:#x} returns={ret1:#x},{ret2:#x}")
        elif cpu != source:
            print("  no saved reply")
    if errors:
        raise ValueError(f"{errors[0]}, output incomplete")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest="action", required=True)
    patch = sub.add_parser("patch", help="write a new diagnostic copy, never in place")
    patch.add_argument("kernel", type=Path)
    patch.add_argument("output", type=Path)
    sub.add_parser("read").add_argument("log", type=Path)
    args = parser.parse_args()
    try:
        if args.action == "patch":
            result = instrument(args.kernel.read_bytes())
            with args.output.open("xb") as f:
                f.write(result)
        else:
            with args.log.open("rb") as f:
                data = f.read(1024 * 1024 + 1)
                if len(data) > 1024 * 1024:
                    raise ValueError("oversized kernel-prev.log")
                report(data)
    except (OSError, ValueError, ImportError) as e:
        parser.error(str(e))


if __name__ == "__main__":
    main()
