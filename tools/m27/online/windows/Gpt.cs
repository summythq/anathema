using System;
using System.Collections.Generic;
using System.IO;
using System.Security.Cryptography;
using static System.BitConverter;

namespace Anathema {
    public static partial class Partition {
        const int Sector = 512;
        const int TableBytes = 128 * 128;

        static uint Crc32(ReadOnlySpan<byte> data) {
            uint crc = uint.MaxValue;
            foreach (byte b in data) {
                crc ^= b;
                for (int bit = 0; bit < 8; bit++)
                    crc = (crc >> 1) ^ ((crc & 1) == 0 ? 0 : 0xedb88320u);
            }
            return ~crc;
        }

        // A disk handle is only ever opened for reading. Trust neither Windows'
        // cached partition list nor a single surviving copy of the GPT.
        public static string DiskProof(uint disk, long bytes, Guid diskId, Guid id, Guid type,
                                       long start, long size, Guid changingType) {
            using var h = CreateFile($@"\\.\PhysicalDrive{disk}", 0x80000000, 3, IntPtr.Zero, 3, 0, IntPtr.Zero);
            Win(!h.IsInvalid);
            Check(ToInt64(Control(h, 0x7405c, 8)) == bytes, "Physical disk length changed");
            return CheckGpt((offset, data) => {
                Check(RandomAccess.Read(h, data, offset) == data.Length, "Short GPT read");
            }, bytes, diskId, id, type, start, size, changingType);
        }

        public static string ImageProof(Stream image, Guid diskId, Guid id, Guid type, long start, long size) {
            return CheckGpt((offset, data) => {
                image.Position = offset;
                image.ReadExactly(data);
            }, image.Length, diskId, id, type, start, size, Guid.Empty);
        }

        static string CheckGpt(Action<long, byte[]> read, long bytes, Guid diskId, Guid id, Guid type,
                               long start, long size, Guid changingType) {
            long last = bytes / Sector - 1;
            Check(bytes % Sector == 0 && last >= 67 && diskId != Guid.Empty, "Invalid GPT disk identity or size");
            var mbr = new byte[Sector];
            read(0, mbr);
            Check(ToUInt16(mbr, 510) == 0xaa55 && mbr[450] == 0xee && ToUInt32(mbr, 454) == 1 &&
                  (ToUInt32(mbr, 458) == last || ToUInt32(mbr, 458) == uint.MaxValue) &&
                  mbr.AsSpan(462, 48).SequenceEqual(new byte[48]), "Missing protective MBR or hybrid MBR");

            (byte[] header, byte[] entries) Copy(long here, long other) {
                var h = new byte[Sector];
                read(here * Sector, h);
                uint crc = ToUInt32(h, 16);
                Array.Clear(h, 16, 4);
                Check(h.AsSpan(0, 8).SequenceEqual("EFI PART"u8) && ToUInt32(h, 8) == 0x10000 &&
                      ToUInt32(h, 12) == 92 && crc == Crc32(h.AsSpan(0, 92)) && ToUInt32(h, 20) == 0 &&
                      h.AsSpan(92).SequenceEqual(new byte[Sector - 92]) && ToInt64(h, 24) == here &&
                      ToInt64(h, 32) == other && new Guid(h.AsSpan(56, 16)) == diskId &&
                      ToUInt32(h, 80) == 128 && ToUInt32(h, 84) == 128, "Damaged or unsupported GPT header");
                long first = ToInt64(h, 40), end = ToInt64(h, 48), table = ToInt64(h, 72);
                Check(first >= 34 && first <= end && end <= last - 33 &&
                      (here == 1 ? table >= 2 && table <= first - 32 : table > end && table <= last - 32),
                      "GPT tables overlap usable sectors");
                var entries = new byte[TableBytes];
                read(table * Sector, entries);
                Check(Crc32(entries) == ToUInt32(h, 88), "Damaged GPT partition list");
                Array.Clear(h, 88, 4);
                return (h, entries);
            }

            var a = Copy(1, last);
            var b = Copy(last, 1);
            Check(a.header.AsSpan(40, 16).SequenceEqual(b.header.AsSpan(40, 16)) &&
                  a.entries.AsSpan().SequenceEqual(b.entries), "The two GPT copies disagree");
            var ids = new HashSet<Guid>();
            var ranges = new List<(long first, long end)>();
            for (int i = 0; i < TableBytes; i += 128) {
                var entry = a.entries.AsSpan(i, 128);
                var kind = new Guid(entry[..16]);
                if (kind == Guid.Empty) continue;
                var part = new Guid(entry.Slice(16, 16));
                long first = ToInt64(entry[32..]), end = ToInt64(entry[40..]);
                Check(part != Guid.Empty && ids.Add(part) && first >= ToInt64(a.header, 40) &&
                      first <= end && end <= ToInt64(a.header, 48) &&
                      !ranges.Exists(r => first <= r.end && end >= r.first), "Overlapping or ambiguous GPT entries");
                ranges.Add((first, end));
                if (part == id) {
                    Check(kind == type && first * Sector == start && (end - first + 1) * Sector == size,
                          "GPT partition type or extent disagrees with Windows");
                    Check((entry[48] & 1) == 0, "This partition is required by the platform. Choose another target or ESP.");
                }
                // After readback Windows changes only the selected Basic Data type.
                // Its old/new type is checked separately, as are all four CRCs.
                if (part == changingType) entry[..16].Clear();
            }
            Check(ids.Contains(id), "Selected partition is missing from the GPT");
            using var proof = IncrementalHash.CreateHash(HashAlgorithmName.SHA256);
            foreach (var data in new[] { mbr, a.header, b.header, a.entries }) proof.AppendData(data);
            return Convert.ToHexString(proof.GetHashAndReset());
        }
    }
}
