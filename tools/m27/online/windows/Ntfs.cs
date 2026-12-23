using System;
using System.Collections.Generic;
using System.IO;
using System.Runtime.InteropServices;
using System.Text;
using Microsoft.Win32.SafeHandles;
using static System.BitConverter;

namespace Anathema {
    public static partial class Partition {
        // With FSCTL_LOCK_VOLUME held, even NTFS metadata controls can return
        // ERROR_NOT_READY. Read only through the lock owner, without reopening a path.
        static void CheckEmptyNtfs(SafeFileHandle h, long size) {
            byte[] Read(long offset, int length) {
                Check(offset >= 0 && offset <= size - length, "NTFS read outside target");
                Win(SetFilePointerEx(h, offset, out long at, 0));
                Check(at == offset, "Cannot seek to NTFS metadata");
                var raw = Marshal.AllocHGlobal(length + Block);
                try {
                    var aligned = new IntPtr((raw.ToInt64() + Block - 1) & -4096L);
                    Win(ReadFile(h, aligned, length, out int count, IntPtr.Zero));
                    Check(count == length, "Short NTFS read");
                    var data = new byte[length];
                    Marshal.Copy(aligned, data, 0, length);
                    return data;
                } finally { Marshal.FreeHGlobal(raw); }
            }
            CheckNtfs(Read);
        }

        // Limit fresh installs to a small, contiguous MFT. Never guess where
        // additional file records might be on a previously busy volume.
        static void CheckNtfs(Func<long,int,byte[]> read) {
            var boot = read(0, Sector);
            Check(boot.AsSpan(3, 8).SequenceEqual("NTFS    "u8) && ToUInt16(boot, 11) == Sector &&
                  ToUInt16(boot, 510) == 0xaa55 && boot[13] > 0 && (boot[13] & (boot[13] - 1)) == 0,
                  "Expected a plain NTFS volume with 512-byte sectors");
            int cluster = boot[13] * Sector;
            int code = (sbyte)boot[64];
            int recordSize = code < 0 && code >= -16 ? 1 << -code : cluster * code;
            long mft = ToInt64(boot, 48);
            Check(mft > 0 && recordSize >= 1024 && recordSize <= 65536 && recordSize % Sector == 0,
                  "Unsupported NTFS file record size");
            long offset = checked(mft * cluster);
            var first = read(offset, recordSize);
            long length = 0;
            foreach (int pos in Attributes(first)) {
                if (ToUInt32(first, pos) != 0x80 || first[pos + 9] != 0) continue;
                int limit = pos + ToInt32(first, pos + 4);
                Check(first[pos + 8] == 1 && pos + 64 <= limit && ToInt64(first, pos + 16) == 0,
                      "Unsupported NTFS master file table");
                int run = pos + ToUInt16(first, pos + 32);
                Check(run >= pos + 64 && run < limit, "Invalid NTFS mapping");
                int n = first[run] & 15, m = first[run] >> 4;
                Check(n >= 1 && n <= 7 && m >= 1 && m <= 7 && run + n + m < limit,
                      "Invalid NTFS extent");
                long clusters = 0, location = 0;
                for (int i = n; i > 0; i--) clusters = clusters * 256 + first[run + i];
                for (int i = m; i > 0; i--) location = location * 256 + first[run + n + i];
                length = ToInt64(first, pos + 56);
                Check(location == mft && length <= checked(clusters * cluster) && length <= ToInt64(first, pos + 48),
                      "Fragmented NTFS master file table. Use a newly formatted empty volume.");
            }
            Check(length >= 16L * recordSize && length <= 32 << 20 && length % recordSize == 0,
                  "Unsupported NTFS master file table length");
            var records = read(offset, (int)length);
            var parents = new HashSet<long>();
            long recycle = -1;
            // Slots 0..15 are reserved NTFS metadata. Check every FILE_NAME,
            // including hard links. A DOS alias accompanies a long name.
            for (int i = 16; i < length / recordSize; i++) {
                var record = records.AsSpan(i * recordSize, recordSize).ToArray();
                int flags = ToUInt16(record, 22);
                if ((flags & 1) == 0) continue;
                bool rootLink = false, allowed = false, reparse = false;
                foreach (int pos in Attributes(record)) {
                    uint type = ToUInt32(record, pos);
                    if (type == 0xc0) reparse = true;
                    if (type != 0x30) continue;
                    int value = pos + ToUInt16(record, pos + 20);
                    int end = pos + ToInt32(record, pos + 4);
                    Check(record[pos + 8] == 0 && value >= pos + 24 && value + 66 <= end &&
                          value + 66 + record[value + 64] * 2 <= end, "Invalid NTFS file name");
                    long parent = ToInt64(record, value) & 0xffffffffffffL;
                    parents.Add(parent);
                    if (parent != 5) continue;
                    rootLink = true;
                    if (record[value + 65] == 2) continue;
                    string name = Encoding.Unicode.GetString(record, value + 66, record[value + 64] * 2);
                    bool bin = name.Equals("$RECYCLE.BIN", StringComparison.OrdinalIgnoreCase);
                    Check(bin || name.Equals("System Volume Information", StringComparison.OrdinalIgnoreCase),
                          "Target contains files. Only an empty partition may be used.");
                    if (bin) recycle = i;
                    allowed = true;
                }
                Check(!rootLink || (allowed && (flags & 2) != 0 && !reparse), "Target contains files or links");
            }
            Check(!parents.Contains(recycle), "Recycle bin is not empty.");
        }

        static IEnumerable<int> Attributes(byte[] record) {
            int fix = ToUInt16(record, 4), count = ToUInt16(record, 6);
            Check(record.AsSpan(0, 4).SequenceEqual("FILE"u8) && count == record.Length / Sector + 1 &&
                  fix >= 42 && fix + 2 * count <= Sector, "Invalid NTFS file record");
            for (int i = 1; i < count; i++) {
                int tail = Sector * i - 2;
                Check(ToUInt16(record, tail) == ToUInt16(record, fix), "Torn NTFS file record");
                Array.Copy(record, fix + 2 * i, record, tail, 2);
            }
            int pos = ToUInt16(record, 20), end = ToInt32(record, 24);
            Check(pos >= 42 && end <= record.Length, "Invalid NTFS attributes");
            while (pos + 4 <= end) {
                if (ToUInt32(record, pos) == uint.MaxValue) yield break;
                int size = ToInt32(record, pos + 4);
                Check(size >= 24 && size <= end - pos, "Invalid NTFS attribute length");
                yield return pos;
                pos += size;
            }
            throw new InvalidDataException("Incomplete NTFS file record");
        }
    }
}
