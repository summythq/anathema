using System;
using System.Collections.Generic;
using System.ComponentModel;
using System.IO;
using System.Runtime.InteropServices;
using System.Text;
using System.Text.RegularExpressions;

namespace Anathema {
    // Boot variables only. Include their four attribute bytes just like efivarfs.
    public static class Firmware {
        const string Global = "{8be4df61-93ca-11d2-aa0d-00e098032b8c}";
        [StructLayout(LayoutKind.Sequential)]
        struct Privilege { public uint Count, Low; public int High; public uint Attributes; }

        [DllImport("kernel32")] static extern IntPtr GetCurrentProcess();
        [DllImport("kernel32")] static extern bool CloseHandle(IntPtr handle);
        [DllImport("advapi32", SetLastError=true)]
        static extern bool OpenProcessToken(IntPtr process, uint rights, out IntPtr token);
        [DllImport("advapi32", CharSet=CharSet.Unicode, SetLastError=true)]
        static extern bool LookupPrivilegeValue(string system, string name, out long luid);
        [DllImport("advapi32", SetLastError=true)]
        static extern bool AdjustTokenPrivileges(IntPtr token, bool disable, ref Privilege priv, uint size, IntPtr old, IntPtr length);
        [DllImport("kernel32", CharSet=CharSet.Unicode, SetLastError=true)]
        static extern uint GetFirmwareEnvironmentVariableEx(string name, string guid, [Out] byte[] data, uint size, out uint attributes);
        [DllImport("kernel32", CharSet=CharSet.Unicode, SetLastError=true)]
        static extern bool SetFirmwareEnvironmentVariableEx(string name, string guid, byte[] data, uint size, uint attributes);
        [DllImport("ntdll")]
        static extern int NtEnumerateSystemEnvironmentValuesEx(int informationClass, byte[] buffer, ref uint length);
        [DllImport("ntdll")] static extern int RtlNtStatusToDosError(int status);

        public static void Enable() {
            if (!OpenProcessToken(GetCurrentProcess(), 0x20, out var token)) throw new Win32Exception();
            try {
                if (!LookupPrivilegeValue(null, "SeSystemEnvironmentPrivilege", out long id)) throw new Win32Exception();
                var p = new Privilege {Count=1, Low=(uint)id, High=(int)(id>>32), Attributes=2};
                if (!AdjustTokenPrivileges(token, false, ref p, 0, IntPtr.Zero, IntPtr.Zero) || Marshal.GetLastWin32Error()!=0)
                    throw new Win32Exception();
            } finally { CloseHandle(token); }
        }

        public static string Read(string name) {
            byte[] data = new byte[65536];
            uint length = GetFirmwareEnvironmentVariableEx(name, Global, data, (uint)data.Length, out uint attrs);
            if (length == 0) {
                if (Marshal.GetLastWin32Error() == 203) return null; // ERROR_ENVVAR_NOT_FOUND
                throw new Win32Exception();
            }
            return Convert.ToHexString(BitConverter.GetBytes(attrs)) + Convert.ToHexString(data, 0, (int)length);
        }

        // Every Boot#### that exists, in BootOrder or not. Probing numbers one by one would stop at the first gap.
        public static string[] BootNames() {
            const int tooSmall = unchecked((int)0xC0000023);
            byte[] data = null;
            uint length = 0;
            for (int i = 0; i < 4; i++) {
                int status = NtEnumerateSystemEnvironmentValuesEx(1, data, ref length); // names only
                if (status == 0 && data != null) return ParseBootNames(data.AsSpan(0, (int)length).ToArray());
                if (status != tooSmall) throw new Win32Exception(RtlNtStatusToDosError(status));
                data = new byte[length];
            }
            throw new InvalidDataException("The firmware variable list keeps changing.");
        }

        // VARIABLE_NAME records: offset of the next one (0 in the last), vendor GUID, NUL terminated UTF-16 name.
        public static string[] ParseBootNames(byte[] data) {
            var names = new List<string>();
            bool order = false;
            for (int at = 0; ; ) {
                if (at > data.Length - 22) throw new InvalidDataException("Damaged firmware variable list.");
                int next = BitConverter.ToInt32(data, at);
                if (next != 0 && (next < 22 || next > data.Length - at))
                    throw new InvalidDataException("Damaged firmware variable list.");
                int size = (next == 0 ? data.Length - at : next) - 20;
                if (new Guid(data.AsSpan(at + 4, 16)) == new Guid(Global)) {
                    string name = Encoding.Unicode.GetString(data, at + 20, size).Split('\0')[0];
                    if (name == "BootOrder") order = true;
                    else if (Regex.IsMatch(name, @"\ABoot[0-9A-F]{4}\z")) names.Add(name);
                }
                if (next == 0) break;
                at += next;
            }
            // BootOrder always exists here. A list without it was not read correctly.
            if (!order) throw new InvalidDataException("The firmware variable list lacks BootOrder.");
            return names.ToArray();
        }

        public static void Write(string name, string hex) {
            if (!Regex.IsMatch(name, @"\ABoot(Order|[0-9A-F]{4})\z"))
                throw new ArgumentException("Unexpected boot variable");
            var bytes = String.IsNullOrEmpty(hex) ? null : Convert.FromHexString(hex);
            var data = bytes == null ? null : bytes[4..];
            if (!SetFirmwareEnvironmentVariableEx(name, Global, data, (uint)(data?.Length ?? 0),
                bytes == null ? 0 : BitConverter.ToUInt32(bytes, 0))) throw new Win32Exception();
        }
    }
}
