"""Refuse a GPT that is damaged, contradicts itself, or has a hybrid MBR beside it.

sfdisk and the kernel repair what they can in memory: one good copy of the table is enough for them. Before a partition
is erased, everything on the disk that says where partitions are has to agree.
"""
from dataclasses import dataclass
import hashlib
import struct
from uuid import UUID
import zlib

from installer import SECTOR, require

FIX = "Repair the partition table with your disk tool first. Nothing was changed."


@dataclass(frozen=True)
class Header:
    here: int
    other: int
    first: int
    last: int
    disk: bytes
    entries: int
    count: int
    crc: int


def sector(src, number):
    src.seek(number * SECTOR)
    data = src.read(SECTOR)
    require(len(data) == SECTOR, "Could not read the partition table")
    return data


def header(src, number, which, digest):
    data = sector(src, number)
    digest.update(data)
    magic, revision, length, crc, zero = struct.unpack_from("<8sIIII", data)
    require(magic == b"EFI PART" and revision == 0x10000 and length == 92 and not zero and not any(data[92:]),
            f"The {which} GPT header is missing or unknown. {FIX}")
    require(zlib.crc32(data[:16] + bytes(4) + data[20:92]) == crc, f"The {which} GPT header is damaged. {FIX}")
    here, other, first, last = struct.unpack_from("<QQQQ", data, 24)
    entries, count, size, entry_crc = struct.unpack_from("<QIII", data, 72)
    require(here == number and count == 128 and size == 128, f"Unsupported {which} GPT header. {FIX}")
    return Header(here, other, first, last, data[56:72], entries, count, entry_crc)


def protective(data, sectors):
    require(data[510:] == b"\x55\xaa", f"No protective MBR. {FIX}")
    records = [data[446 + 16 * i:462 + 16 * i] for i in range(4)]
    require(not any(any(r) for r in records[1:]) and records[0][4] == 0xee,
            "The disk has a hybrid or old-style MBR partition table beside its GPT. Not supported.")
    start, count = struct.unpack_from("<II", records[0], 8)
    # The size is the rest of the disk. Some tools always write the largest number.
    require(start == 1 and count in (min(sectors - 1, 0xffffffff), 0xffffffff), f"Wrong protective MBR. {FIX}")


def table(src, sectors, writing=()):
    """Both copies of the GPT, checked against each other: disk GUID, first and last usable sector, entries."""
    require(sectors > 67, "The disk is too small")
    mbr = sector(src, 0)
    protective(mbr, sectors)
    digest = hashlib.sha256(mbr)
    main = header(src, 1, "first", digest)
    backup = header(src, sectors - 1, "second", digest)
    require((main.other, backup.other) == (sectors - 1, 1), f"The two GPT headers do not point to each other. {FIX}")
    require((main.first, main.last, main.disk, main.count, main.crc)
            == (backup.first, backup.last, backup.disk, backup.count, backup.crc) and UUID(bytes_le=main.disk).int,
            f"The two copies of the GPT disagree. {FIX}")
    length = main.count * 128 // SECTOR
    require(2 <= main.entries and main.entries + length <= main.first <= main.last < backup.entries
            and backup.entries + length <= sectors - 1, f"GPT partition area and tables overlap. {FIX}")
    copies = []
    for head, which in ((main, "first"), (backup, "second")):
        src.seek(head.entries * SECTOR)
        data = src.read(length * SECTOR)
        require(len(data) == length * SECTOR and zlib.crc32(data) == head.crc, f"The {which} GPT list is damaged. {FIX}")
        digest.update(data)
        copies.append(data)
    require(copies[0] == copies[1], f"The two copies of the GPT disagree. {FIX}")
    parts = {}
    for index in range(main.count):
        entry = copies[0][128 * index:128 * index + 128]
        if not any(entry[:16]):  # unused, whatever else a tool has left in it
            continue
        start, end = struct.unpack_from("<QQ", entry, 32)
        ident = UUID(bytes_le=entry[16:32])
        require(main.first <= start <= end <= main.last and ident.int
                and all(end < p[2] or p[2] + p[3] <= start for p in parts.values())
                and all(ident != p[1] for p in parts.values()), f"Overlapping or ambiguous GPT entries. {FIX}")
        if ident in writing:
            require(not (entry[48] & 1), "The platform requires this partition. Choose another target or ESP.")
        parts[index + 1] = (UUID(bytes_le=entry[:16]), ident, start, end - start + 1)
    return UUID(bytes_le=main.disk), main.first, main.last, parts, digest.digest()


def check(src, sectors, seen, writing=()):
    """`seen` is installer.gpt()'s answer from sfdisk. It has to be what the disk says."""
    disk, first, last, parts, proof = table(src, sectors, {UUID(value) for value in writing})
    require(UUID(seen["id"]) == disk and (seen["first"], seen["last"]) == (first, last)
            and {p["num"]: (UUID(p["type"]), UUID(p["uuid"]), p["start"], p["size"]) for p in seen["parts"]} == parts,
            "The partition table on the disk is not the one the system reports")
    return proof
