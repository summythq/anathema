using System;
using System.IO;
using System.Runtime.InteropServices;
using System.Security.Cryptography;
using System.Text;
using Microsoft.Win32.SafeHandles;
using static System.BitConverter;

namespace Anathema {
    public static partial class Partition {
        // As same_superblock in staged.py: block zero of a volume macOS has unmounted has
        // other nx_counters (984 to 1240) and so another checksum than the ring's copy.
        static bool SameSuperblock(byte[] a, byte[] b) =>
            a.AsSpan(8, 976).SequenceEqual(b.AsSpan(8, 976)) && a.AsSpan(1240).SequenceEqual(b.AsSpan(1240));

        // Same narrow set of layouts as previous.py. The old system may have been
        // booted, so block zero alone cannot tell us how many volumes are present.
        static byte[] Checkpoint(Func<long,byte[]> read, long size, bool fresh = false) {
            var first = Checked(read(0));
            Check(ToUInt16(first, 24) == 1 && Encoding.ASCII.GetString(first, 32, 4) == "NXSB" &&
                  ToInt32(first, 36) == Block && ToInt64(first, 40) == size / Block &&
                  new Guid(first.AsSpan(72,16)) != Guid.Empty, "Expected an exact-size APFS container");
            int count = ToInt32(first, 104);
            long start = ToInt64(first, 112);
            Check(count > 0 && count <= 4096 && start > 0 && start <= size / Block - count,
                  "Unsupported APFS checkpoint area");
            var latest = first;
            long position = -1;
            var maps = new ulong[count];
            for (long i = start; i < start + count; i++) {
                var data = read(i);
                if (Array.TrueForAll(data, b => b == 0)) continue;
                Checked(data);
                if (ToUInt16(data, 24) == 12) {
                    if ((data[32] & 1) != 0) maps[i - start] = ToUInt64(data, 16); // CHECKPOINT_MAP_LAST
                    continue;
                }
                Check(data.AsSpan(32,16).SequenceEqual(first.AsSpan(32,16)) &&
                      data.AsSpan(104,16).SequenceEqual(first.AsSpan(104,16)) &&
                      data.AsSpan(72,16).SequenceEqual(first.AsSpan(72,16)) && ToUInt16(data, 24) == 1,
                      "Inconsistent APFS checkpoint");
                ulong xid = ToUInt64(data, 16), newest = ToUInt64(latest, 16);
                Check(xid != newest || SameSuperblock(data, latest), "Conflicting APFS checkpoints");
                if (xid >= newest) {
                    latest = data;
                    position = i - start;
                }
            }
            int begin = ToInt32(latest, 136), length = ToInt32(latest, 140);
            Check(ToUInt64(latest, 16) > 0 && begin >= 0 && begin < count && length >= 2 && length <= count &&
                  position == (begin + length - 1) % count, "Missing or misplaced APFS checkpoint");
            Check(!fresh || first.AsSpan().SequenceEqual(latest), "Staged APFS checkpoint has advanced");
            Check(maps[(position + count - 1) % count] == ToUInt64(latest, 16), "Missing APFS checkpoint map");
            return latest;
        }

        // As known_volume in previous.py: Preboot is ours. VM (swap) and the updater's Update
        // are what macOS adds by itself at its first start. Any other volume stops the plan.
        static bool KnownVolume(byte[] vol, int index) {
            string by = Encoding.ASCII.GetString(vol, 272, 32).Split('\0')[0].Split(" (")[0];
            string name = Encoding.ASCII.GetString(vol, 704, 256).Split('\0')[0];
            bool ours = by == "anathema apfs-mkimage" || by == "anathema-media apfs_write";
            int role = ToUInt16(vol, 964);
            if (index == 0) return ours && name == "M27" && role == 0;
            return (ours && name == "Preboot" && role == 0x10) || (by == "apfs_boot_util" && name == "VM" && role == 0x8) ||
                   (by == "com.apple.Mobi" && name == "Update" && role == 0xc0);
        }

        static byte[] PreviousVolume(Func<long,byte[]> read, byte[] nx, byte[] leaf, int index) {
            ulong oid = ToUInt64(nx, 184 + 8 * index), xid = ToUInt64(nx, 16), selected = 0;
            int table = ToUInt16(leaf, 42), record = 0;
            for (int i = 0; i < ToInt32(leaf, 36); i++) {
                int key = 56 + table + ToUInt16(leaf, 56 + 4 * i);
                int value = Block - 40 - ToUInt16(leaf, 58 + 4 * i);
                Check(key + 16 <= value && value <= Block - 56, "Invalid APFS object offsets");
                ulong version = ToUInt64(leaf, key + 8);
                if (ToUInt64(leaf, key) != oid || version == 0 || version > xid) continue;
                Check(version > selected, "Ambiguous APFS volume version");
                selected = version;
                record = value;
            }
            Check(record != 0 && ToInt32(leaf, record) == 0 && ToInt32(leaf, record + 4) == Block,
                  "Missing or unsupported APFS volume record");
            var vol = Checked(read(ToInt64(leaf, record + 8)));
            Check(ToUInt64(vol, 8) == oid && ToUInt64(vol, 16) == selected && ToUInt16(vol, 24) == 13 &&
                  Encoding.ASCII.GetString(vol, 32, 4) == "APSB" && ToInt32(vol, 36) == index &&
                  (vol[264] & 1) != 0 && KnownVolume(vol, index),
                  "Expected an unencrypted Anathema M27 installation");
            return vol;
        }

        static string Installed(Func<long,byte[]> read, long size) {
            var nx = Checkpoint(read, size);
            int count = 0, slots = ToInt32(nx, 180);
            while (count < 100 && ToUInt64(nx, 184 + 8 * count) != 0) count++;
            Check(ToUInt64(nx, 16) != 0 && count >= 1 && count <= 4 && slots >= count && slots <= 100,
                  "Unexpected APFS volume set");
            for (int i = count; i < 100; i++)
                Check(ToUInt64(nx, 184 + 8 * i) == 0, "Unexpected extra APFS volume");
            for (int i = 0; i < count; i++)
                for (int j = 0; j < i; j++)
                    Check(ToUInt64(nx, 184 + 8 * i) != ToUInt64(nx, 184 + 8 * j), "Unexpected APFS volume set");
            long mapAt = ToInt64(nx, 160);
            var map = Checked(read(mapAt));
            long leafAt = ToInt64(map, 48);
            var leaf = Checked(read(leafAt));
            int rows = ToInt32(leaf, 36), table = ToUInt16(leaf, 42);
            Check(ToInt64(map, 8) == mapAt && ToUInt16(map, 24) == 11 && ToInt64(leaf, 8) == leafAt &&
                  ToUInt32(leaf, 24) == 0x40000002 && ToInt32(leaf, 28) == 11 && ToInt32(leaf, 32) == 7 &&
                  ToUInt16(leaf, 40) == 0 && rows >= count && rows <= 112 && table >= rows * 4 &&
                  table <= Block - 40 - 56 - rows * 32, "Unsupported APFS volume map");
            using var digest = IncrementalHash.CreateHash(HashAlgorithmName.SHA256);
            digest.AppendData(nx);
            Guid system = Guid.Empty;
            var seen = new System.Collections.Generic.HashSet<Guid>();
            var roles = new System.Collections.Generic.HashSet<ushort>();
            for (int i = 0; i < count; i++) {
                var vol = PreviousVolume(read, nx, leaf, i);
                var id = Guid.ParseExact(Convert.ToHexString(vol, 240, 16), "N");
                Check(id != Guid.Empty && seen.Add(id), "Invalid APFS volume UUID");
                Check(roles.Add(ToUInt16(vol, 964)), "Expected an unencrypted Anathema M27 installation");
                if (i == 0) system = id;
                digest.AppendData(vol);
            }
            return system.ToString("D") + ":" + Convert.ToHexString(digest.GetHashAndReset()).ToLowerInvariant();
        }

        public static string InspectPrevious(Stream src, long size) {
            Check(size > 0 && size % Block == 0 && src.Length == size, "Wrong partition length");
            return Installed(n => ReadRaw(src, n), size);
        }

        static SafeFileHandle OpenApfs(uint disk, uint number, Guid id, long start, long size, bool write) {
            Check(Environment.Is64BitProcess && number > 0 && id != Guid.Empty && start > 0 &&
                  start % Block == 0 && size > 0 && size % Block == 0, "Invalid APFS partition identity");
            // Unknown GPT types need not have a drive letter or volume GUID. Never
            // accept an arbitrary path, a whole disk, or an offset into a disk.
            string path = $@"\\?\GLOBALROOT\Device\Harddisk{disk}\Partition{number}";
            var h = CreateFile(path, write ? 0xc0000000u : 0x80000000u, 3, IntPtr.Zero, 3,
                               write ? 0x80000000u : 0, IntPtr.Zero);
            Win(!h.IsInvalid);
            return h;
        }

        static void CheckApfsHandle(SafeFileHandle h, uint disk, uint number, Guid id, long start, long size) {
            var device = Control(h, 0x2d1080, 12); // IOCTL_STORAGE_GET_DEVICE_NUMBER
            Check(ToUInt32(device, 0) == 7 && ToUInt32(device, 4) == disk && ToUInt32(device, 8) == number,
                  $"Wrong APFS device ({ToUInt32(device, 0)}, {ToUInt32(device, 4)}, {ToUInt32(device, 8)})");
            var part = Control(h, 0x70048, 144); // IOCTL_DISK_GET_PARTITION_INFO_EX
            Check(ToUInt32(part, 0) == 1 && ToInt64(part, 8) == start && ToInt64(part, 16) == size &&
                  ToUInt32(part, 24) == number && part[29] == 0 &&
                  new Guid(part.AsSpan(32,16)) == new Guid("7c3457ef-0000-11aa-aa11-00306543ecac") &&
                  new Guid(part.AsSpan(48,16)) == id && (ToUInt64(part, 64) & 0x7fffffffffffffffUL) == 0,
                  "The open APFS partition no longer matches the confirmed GPT entry");
        }

        static string ReadInstalled(SafeFileHandle h, long size) {
            var raw = Marshal.AllocHGlobal(2 * Block);
            var aligned = new IntPtr((raw.ToInt64() + Block - 1) & -4096L);
            try {
                return Installed(n => {
                    Check(n >= 0 && n < size / Block, "APFS pointer outside the partition");
                    Win(SetFilePointerEx(h, n * Block, out long pos, 0));
                    Check(pos == n * Block, "Cannot seek to APFS object");
                    Win(ReadFile(h, aligned, Block, out int bytes, IntPtr.Zero));
                    Check(bytes == Block, "Short APFS object");
                    var data = new byte[Block];
                    Marshal.Copy(aligned, data, 0, Block);
                    return data;
                }, size);
            } finally {
                Marshal.FreeHGlobal(raw);
            }
        }

        public static string ProbeInstalled(uint disk, uint number, Guid id, long start, long size) {
            using var h = OpenApfs(disk, number, id, start, size, false);
            CheckApfsHandle(h, disk, number, id, start, size);
            return ReadInstalled(h, size);
        }

        public static void Reinstall(uint disk, uint number, Guid id, long start, long size, string previous,
                                     Stream src, string uuid, string hash, Action verifyBoot, Action publish) {
            using var h = OpenApfs(disk, number, id, start, size, true);
            CheckApfsHandle(h, disk, number, id, start, size);
            Control(h, 0x90018); // FSCTL_LOCK_VOLUME, never fall back to a whole-disk write
            CheckImage(src, size, uuid, hash);
            // Reading a full image from WSL can take minutes. Recheck the old
            // boot files after that delay while the partition is still locked.
            verifyBoot();
            CheckApfsHandle(h, disk, number, id, start, size);
            Check(ReadInstalled(h, size) == previous, "Previous APFS installation changed before writing");
            Control(h, 0x90020); // FSCTL_DISMOUNT_VOLUME
            // The raw APFS partition has no NTFS cluster boundary. The Windows RAW
            // driver rejects NTFS's extended DASD request even with the lock held.
            WriteVerified(h, size, src, hash);
            CheckApfsHandle(h, disk, number, id, start, size);
            publish();
        }
    }
}
