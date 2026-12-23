using System;
using System.ComponentModel;
using System.IO;
using System.Runtime.InteropServices;
using System.Security.Cryptography;
using System.Text;
using Microsoft.Win32.SafeHandles;

namespace Anathema {
    public static partial class Partition {
        const int Block = 4096;
        const int Chunk = 4 * 1024 * 1024;

        static void Check(bool valid, string message) {
            if (!valid) throw new InvalidDataException(message);
        }

        public static string FileHash(Stream src) {
            // A FileStream over \\wsl.localhost pays for each small read. Match the
            // volume writer's chunk size and still hash the entire file, including holes.
            using var digest = IncrementalHash.CreateHash(HashAlgorithmName.SHA256);
            var data = new byte[Chunk];
            int count;
            while ((count = src.Read(data, 0, data.Length)) > 0)
                digest.AppendData(data, 0, count);
            return Convert.ToHexString(digest.GetHashAndReset());
        }

        // Only fresh containers made by anathema-media, never an arbitrary APFS disk.
        static byte[] ReadRaw(Stream src, long number) {
            Check(number >= 0 && number < src.Length / Block, "APFS pointer outside the image");
            src.Position = number * Block;
            var b = new byte[Block];
            src.ReadExactly(b);
            return b;
        }

        static byte[] ReadBlock(Stream src, long number) => Checked(ReadRaw(src, number));

        static byte[] Checked(byte[] b) {
            const ulong mod = 0xffffffff;
            ulong a = 0, sum = 0;
            for (int i = 8; i < Block; i += 4) {
                a = (a + BitConverter.ToUInt32(b, i)) % mod;
                sum = (sum + a) % mod;
            }
            ulong first = mod - (a + sum) % mod;
            ulong second = mod - (a + first) % mod;
            Check(BitConverter.ToUInt64(b, 0) == ((second << 32) | first), "APFS checksum mismatch");
            return b;
        }

        static byte[] Volume(Stream src, byte[] nx, byte[] leaf, int index) {
            // Both writers emit a single fixed-size root leaf. Keys follow the table,
            // values grow back from the 40-byte footer. Check the map against nx_fs_oid.
            int table = BitConverter.ToUInt16(leaf, 42);
            int key = 56 + table + 16 * index;
            int value = Block - 40 - 16 * (index + 1);
            long oid = BitConverter.ToInt64(nx, 184 + index * 8);
            Check(table >= 8 && 56 + table + 32 <= Block - 40 - 32 &&
                  BitConverter.ToUInt16(leaf, 56 + index * 4) == 16 * index &&
                  BitConverter.ToUInt16(leaf, 58 + index * 4) == 16 * (index + 1) &&
                  oid > 0 && BitConverter.ToInt64(leaf, key) == oid &&
                  BitConverter.ToInt32(leaf, value) == 0 && BitConverter.ToInt32(leaf, value + 4) == Block,
                  "Invalid APFS volume map");
            var volume = ReadBlock(src, BitConverter.ToInt64(leaf, value + 8));
            Check(Encoding.ASCII.GetString(volume, 32, 4) == "APSB" &&
                  BitConverter.ToInt64(volume, 8) == oid && BitConverter.ToInt32(volume, 36) == index &&
                  BitConverter.ToUInt16(volume, 964) == (index == 0 ? 0 : 0x10),
                  "Unexpected APFS volume identity or role");
            return volume;
        }

        public static void CheckImage(Stream src, long size, string uuid, string digest) {
            Check(size > 0 && size % Block == 0 && src.Length == size, "Image does not exactly fit partition");
            var nx = Checkpoint(n => ReadRaw(src, n), size, true);
            int slots = BitConverter.ToInt32(nx, 180);
            Check(slots >= 2 && slots <= 100, "Expected the system and Preboot APFS volumes");
            for (int i = 2; i < 100; i++)
                Check(BitConverter.ToUInt64(nx, 184 + 8 * i) == 0, "Unexpected extra APFS volume");
            var map = ReadBlock(src, BitConverter.ToInt64(nx, 160));
            var leaf = ReadBlock(src, BitConverter.ToInt64(map, 48));
            Check(BitConverter.ToUInt32(leaf, 32) == 7 && BitConverter.ToUInt32(leaf, 36) == 2 &&
                  BitConverter.ToUInt16(leaf, 40) == 0 && BitConverter.ToInt64(nx, 184) != BitConverter.ToInt64(nx, 192),
                  "Expected the system and Preboot APFS volumes");
            var volume = Volume(src, nx, leaf, 0);
            var preboot = Volume(src, nx, leaf, 1);
            Check(new Guid(volume.AsSpan(240, 16)) != Guid.Empty && new Guid(preboot.AsSpan(240, 16)) != Guid.Empty &&
                  !volume.AsSpan(240, 16).SequenceEqual(preboot.AsSpan(240, 16)) &&
                  Convert.ToHexString(volume, 240, 16) == Guid.ParseExact(uuid, "D").ToString("N").ToUpperInvariant(),
                  "APFS volume does not match boot UUID");
            src.Position = 0;
            Check(FileHash(src).Equals(digest, StringComparison.OrdinalIgnoreCase),
                  "Staged APFS image changed");
            src.Position = 0;
        }

        // VOLUME_DISK_EXTENTS on 64-bit Windows. A spanned or relocated volume is never eligible.
        public static void CheckExtent(byte[] extent, uint disk, long start, long size) {
            Check(extent.Length == 32 && BitConverter.ToUInt32(extent, 0) == 1 &&
                  BitConverter.ToUInt32(extent, 8) == disk &&
                  BitConverter.ToInt64(extent, 16) == start && BitConverter.ToInt64(extent, 24) == size,
                  "The open volume no longer matches the selected partition");
        }

        [DllImport("kernel32.dll", CharSet=CharSet.Unicode, SetLastError=true)]
        static extern SafeFileHandle CreateFile(string path, uint access, uint share, IntPtr security,
                                                uint disposition, uint flags, IntPtr template);
        [DllImport("kernel32.dll", SetLastError=true)]
        static extern bool DeviceIoControl(SafeFileHandle h, uint code, IntPtr input, int ilen,
                                            [Out] byte[] output, int olen, out int count, IntPtr overlapped);
        [DllImport("kernel32.dll", SetLastError=true)]
        static extern bool WriteFile(SafeFileHandle h, IntPtr data, int len, out int count, IntPtr overlapped);
        [DllImport("kernel32.dll", SetLastError=true)]
        static extern bool ReadFile(SafeFileHandle h, IntPtr data, int len, out int count, IntPtr overlapped);
        [DllImport("kernel32.dll", SetLastError=true)]
        static extern bool SetFilePointerEx(SafeFileHandle h, long offset, out long pos, uint origin);
        [DllImport("kernel32.dll", SetLastError=true)]
        static extern bool FlushFileBuffers(SafeFileHandle h);
        [DllImport("kernel32.dll", CharSet=CharSet.Unicode, SetLastError=true)]
        static extern uint GetFinalPathNameByHandle(SafeFileHandle h, StringBuilder path, uint length, uint flags);
        [DllImport("kernel32.dll", CharSet=CharSet.Unicode, SetLastError=true)]
        static extern bool GetVolumeInformation(string path, IntPtr label, uint labelLength, out uint serial,
            out uint maxComponent, out uint flags, StringBuilder fs, uint fsLength);
        [DllImport("kernel32.dll", CharSet=CharSet.Unicode, SetLastError=true)]
        static extern bool GetDiskFreeSpaceEx(string path, out ulong available, out ulong total, out ulong free);

        static void Win(bool success) {
            if (!success) throw new Win32Exception(Marshal.GetLastWin32Error());
        }

        static byte[] Control(SafeFileHandle h, uint code, int length = 0) {
            var buffer = new byte[length];
            if (!DeviceIoControl(h, code, IntPtr.Zero, 0, buffer, length, out int bytes, IntPtr.Zero)) {
                var error = new Win32Exception(Marshal.GetLastWin32Error());
                throw new IOException($"Device control 0x{code:X} failed ({error.NativeErrorCode}): {error.Message}", error);
            }
            Check(bytes == length, "Unexpected control response");
            return buffer;
        }

        public static string ResolveEsp(uint disk, uint number) {
            // A hidden ESP can be missing from Get-Volume. Resolve the existing
            // Microsoft loader to a volume GUID without assigning a drive letter.
            Check(number > 0, "Missing EFI partition number");
            const string boot = @"EFI\Microsoft\Boot\bootmgfw.efi";
            using var file = File.OpenRead($@"\\?\GLOBALROOT\Device\Harddisk{disk}\Partition{number}\{boot}");
            var path = new StringBuilder(512);
            uint length = GetFinalPathNameByHandle(file.SafeFileHandle, path, (uint)path.Capacity, 1);
            Win(length != 0);
            Check(length < path.Capacity && path.ToString().EndsWith(@"\" + boot, StringComparison.OrdinalIgnoreCase),
                  "Unexpected EFI path");
            return path.ToString(0, (int)length - boot.Length);
        }

        public static ulong EspSpace(Guid volume, uint disk, long start, long size) {
            string name = @"\\?\Volume" + volume.ToString("B");
            using var h = CreateFile(name, 0, 7, IntPtr.Zero, 3, 0, IntPtr.Zero);
            Win(!h.IsInvalid);
            CheckExtent(Control(h, 0x560000, 32), disk, start, size);
            var fs = new StringBuilder(64);
            Win(GetVolumeInformation(name + @"\", IntPtr.Zero, 0, out _, out _, out uint flags, fs, (uint)fs.Capacity));
            Check(fs.ToString() == "FAT32" && (flags & 0x80000) == 0, "Expected a writable FAT32 ESP");
            Win(GetDiskFreeSpaceEx(name + @"\", out ulong available, out _, out _));
            return available;
        }

        public static void FlushEsp(Guid volume) {
            using var h = CreateFile(@"\\?\Volume" + volume.ToString("B"), 0x40000000, 3,
                                     IntPtr.Zero, 3, 0, IntPtr.Zero);
            Win(!h.IsInvalid);
            Win(FlushFileBuffers(h));
        }

        // FSCTL_LOCK_VOLUME excludes directory opens too. Bind the directory check
        // to the in-use NTFS file records, then compare again through the lock.
        // A new file, hard link, rename or stream changes the record set or bytes.
        static byte[] FileRecords(SafeFileHandle h) {
            var info = Control(h, 0x90064, 96); // FSCTL_GET_NTFS_VOLUME_DATA
            int size = BitConverter.ToInt32(info, 48);
            long length = BitConverter.ToInt64(info, 56);
            Check(size >= 512 && size <= 65536 && length >= 16L * size && length % size == 0,
                  "Invalid NTFS file record bounds");
            var record = new byte[size + 16];
            using var digest = IncrementalHash.CreateHash(HashAlgorithmName.SHA256);
            digest.AppendData(info, 0, 8); // volume serial
            var input = Marshal.AllocHGlobal(8);
            try {
                // GET_NTFS_FILE_RECORD returns the highest in-use record <= the
                // request. Slots 0..15 are NTFS's own mutable volume metadata.
                for (long next = length / size - 1; next >= 16; ) {
                    Marshal.WriteInt64(input, next);
                    Win(DeviceIoControl(h, 0x90068, input, 8, record, record.Length, out int count, IntPtr.Zero));
                    long id = BitConverter.ToInt64(record, 0) & 0xffffffffffffL;
                    Check(count >= 12 + size && BitConverter.ToInt32(record, 8) == size && id <= next,
                          "Cannot verify NTFS file records");
                    if (id < 16) break;
                    digest.AppendData(record, 0, 12 + size);
                    next = id - 1;
                }
                return digest.GetHashAndReset();
            } finally {
                Marshal.FreeHGlobal(input);
            }
        }

        static byte[] EmptyNtfs(SafeFileHandle h, Guid volume) {
            var before = FileRecords(h);
            var root = new DirectoryInfo(@"\\?\Volume" + volume.ToString("B") + @"\");
            foreach (var item in root.GetFileSystemInfos()) {
                bool bin = item.Name.Equals("$RECYCLE.BIN", StringComparison.OrdinalIgnoreCase);
                Check((bin || item.Name.Equals("System Volume Information", StringComparison.OrdinalIgnoreCase))
                      && item is DirectoryInfo && !item.Attributes.HasFlag(FileAttributes.ReparsePoint),
                      "Target contains files or links. Only an empty partition may be used.");
                if (bin) Check(((DirectoryInfo)item).GetFileSystemInfos().Length == 0, "Recycle bin is not empty.");
            }
            return before;
        }

        public static void Install(Guid volume, uint disk, long start, long size, Stream src, string uuid, string hash) {
            Check(Environment.Is64BitProcess && start > 0 && start % Block == 0, "Invalid partition bounds");
            // Construct a volume GUID path only. Never open PhysicalDrive or address the GPT.
            using var h = CreateFile(@"\\?\Volume" + volume.ToString("B"), 0xc0000000, 3,
                                     IntPtr.Zero, 3, 0x80000000, IntPtr.Zero);
            Win(!h.IsInvalid);
            CheckExtent(Control(h, 0x560000, 32), disk, start, size);
            var empty = EmptyNtfs(h, volume);
            Control(h, 0x90018); // FSCTL_LOCK_VOLUME, released on handle close
            // A full hash over WSL can take minutes. Keep new files off the checked
            // target during that window, and leave NTFS mounted if verification fails.
            CheckImage(src, size, uuid, hash);
            CheckExtent(Control(h, 0x560000, 32), disk, start, size);
            Check(FileRecords(h).AsSpan().SequenceEqual(empty),
                  "NTFS contents changed before locking. Check that the target is still empty.");
            Control(h, 0x90020); // FSCTL_DISMOUNT_VOLUME
            Control(h, 0x90083); // allow the last sectors beyond NTFS's usable clusters
            WriteVerified(h, size, src, hash);
        }

        static void WriteVerified(SafeFileHandle h, long size, Stream src, string hash) {
            Win(SetFilePointerEx(h, 0, out long start, 0));
            Check(start == 0, "Could not rewind volume before writing");
            var data = new byte[Chunk];
            var raw = Marshal.AllocHGlobal(Chunk + Block);
            var aligned = new IntPtr((raw.ToInt64() + Block - 1) & -4096L);
            try {
                for (long left = size; left > 0; ) {
                    int n = (int)Math.Min(left, Chunk);
                    src.ReadExactly(data, 0, n);
                    Marshal.Copy(data, 0, aligned, n);
                    Win(WriteFile(h, aligned, n, out int written, IntPtr.Zero));
                    Check(written == n, "Short volume write");
                    left -= n;
                }
                Win(FlushFileBuffers(h));
                Win(SetFilePointerEx(h, 0, out long pos, 0));
                Check(pos == 0, "Could not rewind volume");
                using var digest = IncrementalHash.CreateHash(HashAlgorithmName.SHA256);
                for (long left = size; left > 0; ) {
                    int n = (int)Math.Min(left, Chunk);
                    Win(ReadFile(h, aligned, n, out int read, IntPtr.Zero));
                    Check(read == n, "Short volume read");
                    Marshal.Copy(aligned, data, 0, n);
                    digest.AppendData(data, 0, n);
                    left -= n;
                }
                Check(Convert.ToHexString(digest.GetHashAndReset()).Equals(hash, StringComparison.OrdinalIgnoreCase),
                      "Partition readback failed");
            } finally {
                Marshal.FreeHGlobal(raw);
            }
        }
    }
}
