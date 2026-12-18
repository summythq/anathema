using System.Diagnostics;
using System.Security.Cryptography;
using System.Text;
using System.Text.Json;
using Microsoft.Win32;

namespace Anathema;

internal enum Step { Welcome, Check, License, Account, Build, Pick, Confirm, Write, Done }

internal sealed record Part(string Kind, string Name, string Status, string Detail, string Id, string Technical)
{
    internal bool Blocks => Kind is "cpu" or "firmware" && Status == "unsupported";
    internal string Label => Kind switch {
        "cpu" => "Processor", "ram" => "Memory", "gpu" => "Graphics", "storage" => "Storage",
        "firmware" => "Firmware", "secure-boot" => "Secure Boot", "audio" => "Audio",
        "network" => "Network", "usb" => "USB", _ => Kind
    };
    internal string Verdict => Status switch {
        "supported" => "Works", "partial" => "Partly", "unsupported" => "Not yet", _ => "Untested"
    };
}

internal sealed record UsbDrive(uint Number, string Name, long Size, string[] Volumes,
    string Fingerprint, string Blocked, bool Removable, bool SystemDisk, string Bus = "USB")
{
    /// A drive inside the computer (not on the USB bus). Only listed when the advanced tick is on.
    internal bool Internal => !string.Equals(Bus, "USB", StringComparison.OrdinalIgnoreCase);
    internal string Location => $"Disk {Number}" + (Internal ? ", " + Texts.InternalWord : "");
    internal string VolumeText => Volumes.Length == 0 ? Texts.NoVolumes : string.Join(", ", Volumes);
    /// `{size}  /  {location}  /  {volumes}`
    internal string Detail => string.Join(Texts.Separator, Rules.GB(Size), Location, VolumeText);

    /// Why this drive cannot be chosen (DESIGN.md 7.3), or an empty string when it can.
    internal string Problem(long bytes, bool showInternal = false)
    {
        if (SystemDisk) return Texts.ReasonNotRemovable;
        if (!Removable && !showInternal) return Texts.ReasonNotRemovable;
        if (!Rules.Hash(Fingerprint)) return Texts.ReasonCannotIdentify;
        if (Blocked != "") return Blocked;
        if (Size < 30_500_000_000) return Texts.ReasonTooSmall;
        return Size < bytes ? Texts.ReasonImageTooBig : "";
    }
}

internal sealed record BuiltImage(long Size, string Digest, string[] Instructions)
{
    internal bool Valid => Size > 0 && Size % 512 == 0 && Rules.Hash(Digest);
}

internal sealed record EnvironmentInfo(long LinuxFree, long WindowsFree, long? VirtualDiskFree,
    string VirtualDiskDrive, bool SameDrive, long Cached, bool Resume, bool Busy = false,
    string Mode = "wsl", int Cores = 0, int Jobs = 0, int Clang = 0)
{
    internal bool Native => Mode == "native";
    internal const long GiB = 1L << 30;
    internal const long WorkingMinimum = 40 * GiB;
    internal const long PackageApprox = 19_000_000_000;
    internal const long OutputMinimum = 31_000_000_000;
    internal long WindowsNeed => OutputMinimum;
    internal long LinuxNeed => (Resume ? 0 : WorkingMinimum) + Math.Max(0, PackageApprox - Cached);

    internal string Problem()
    {
        if (Busy) return Native ? Texts.NativeBusyShort : Texts.BusyShort;
        if (Native) {
            // The build folder and the Windows image share the profile drive, so one check covers both.
            if (Clang < 17) return Texts.NativeNotReady;
            return LinuxFree < LinuxNeed + WindowsNeed
                ? Texts.NativeSpaceShort(Rules.GB(LinuxNeed + WindowsNeed),Rules.GB(LinuxFree)) : "";
        }
        if (LinuxFree < LinuxNeed) return Texts.WslFreeShort(Rules.GB(LinuxNeed));
        if (WindowsFree < WindowsNeed) return Texts.WindowsProfileShort(Rules.GB(WindowsNeed), Rules.GB(WindowsFree));
        if (VirtualDiskFree is long physical && physical < LinuxNeed + (SameDrive ? WindowsNeed : 0))
            return Texts.WslHostShort(VirtualDiskDrive, Rules.GB(physical), Rules.GB(LinuxNeed + (SameDrive ? WindowsNeed : 0)));
        return "";
    }

    internal static EnvironmentInfo From(JsonElement ev)
    {
        var profile = Path.GetPathRoot(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData))!;
        if (ev.Text("mode") == "native")
            return new(ev.Number("free"), new DriveInfo(profile).AvailableFreeSpace, null, profile.TrimEnd('\\'), true,
                ev.Number("cached"), ev.Flag("resume"), ev.Flag("busy"),
                "native", (int)ev.Number("cores"), (int)ev.Number("jobs"), (int)ev.Number("clang"));
        string? host = null;
        long? hostFree = null;
        try {
            using var lxss = Registry.CurrentUser.OpenSubKey(@"Software\Microsoft\Windows\CurrentVersion\Lxss");
            if (lxss?.GetValue("DefaultDistribution") is string id) {
                using var distro = lxss.OpenSubKey(id);
                if (distro?.GetValue("BasePath") is string path) {
                    if (path.StartsWith(@"\\?\", StringComparison.Ordinal)) path = path[4..];
                    host = Path.GetPathRoot(path);
                    if (!string.IsNullOrEmpty(host)) {
                        hostFree = new DriveInfo(host).AvailableFreeSpace;
                        // The virtual disk keeps blocks Linux has freed and reuses them before it grows,
                        // so that slack counts as room on the host drive too.
                        var vhdx = new FileInfo(Path.Combine(path,"ext4.vhdx"));
                        if (vhdx.Exists && ev.Number("used") > 0)
                            hostFree += Rules.VirtualSlack(vhdx.Length, ev.Number("used"));
                    }
                }
            }
        }
        catch (Exception e) when (e is IOException or UnauthorizedAccessException or ArgumentException) { }
        return new(ev.Number("free"), new DriveInfo(profile).AvailableFreeSpace, hostFree,
            host?.TrimEnd('\\') ?? "the WSL host", string.Equals(profile,host,StringComparison.OrdinalIgnoreCase),
            ev.Number("cached"), ev.Flag("resume"), ev.Flag("busy"));
    }
}

internal static class Rules
{
    /// Space inside a dynamic virtual disk that Linux no longer uses. The file never shrinks on its own,
    /// so those blocks are refilled before the disk grows on the host drive.
    internal static long VirtualSlack(long fileSize, long used) => Math.Max(0, fileSize - used);

    internal static string GB(long bytes) => $"{bytes / 1e9:0.#} GB";
    internal static bool Hash(string s) => s.Length == 64 && s.All(char.IsAsciiHexDigit);

    internal static string AccountProblem(string name, string password, string again)
    {
        if (name.Length is 0 or > 31 || !char.IsAsciiLetter(name[0]) ||
            name.Any(c => !char.IsAsciiLetterOrDigit(c) && c != '_'))
            return Texts.UserProblem;
        if (password.EnumerateRunes().Count() < 4 || password.Any(char.IsControl)) return Texts.PasswordShort;
        if (password != again) return Texts.PasswordMismatch;
        return "";
    }

    internal static bool CanConfirm(UsbDrive? disk, BuiltImage? image, bool backup, string typed, bool showInternal = false) =>
        backup && image is { Valid: true } && disk != null && disk.Problem(image.Size, showInternal) == ""
            && disk.Name.Length > 0 && string.Equals(disk.Name, typed, StringComparison.Ordinal);

    internal static bool LicenseMatches(string text, string digest) =>
        text.Length != 0 && Hash(digest) && Convert.ToHexString(SHA256.HashData(Encoding.UTF8.GetBytes(text)))
            .Equals(digest, StringComparison.OrdinalIgnoreCase);

    internal static string Text(this JsonElement obj, string name) =>
        obj.ValueKind == JsonValueKind.Object && obj.TryGetProperty(name, out var v) && v.ValueKind == JsonValueKind.String
            ? v.GetString() ?? "" : "";

    internal static long Number(this JsonElement obj, string name) =>
        obj.ValueKind == JsonValueKind.Object && obj.TryGetProperty(name, out var v) && v.ValueKind == JsonValueKind.Number && v.TryGetInt64(out var n)
            ? n : 0;

    internal static bool Flag(this JsonElement obj, string name) =>
        obj.ValueKind == JsonValueKind.Object && obj.TryGetProperty(name, out var v) && v.ValueKind == JsonValueKind.True;

    internal static string[] Strings(this JsonElement obj, string name) =>
        obj.TryGetProperty(name, out var v) && v.ValueKind == JsonValueKind.Array
            ? v.EnumerateArray().Where(j => j.ValueKind == JsonValueKind.String).Select(j => j.GetString()!).ToArray() : [];
}

internal sealed class Phase
{
    internal List<Part> Parts { get; } = [];
    internal List<UsbDrive> Disks { get; } = [];
    internal List<string> Limits { get; } = [];
    internal string Issue { get; private set; } = "";
    internal string Board { get; private set; } = "";
    internal string License { get; private set; } = "";
    internal string Digest { get; private set; } = "";
    internal string ErrorCode { get; private set; } = "";
    internal string Error { get; private set; } = "";
    internal string Hint { get; private set; } = "";
    internal EnvironmentInfo? Environment { get; private set; }
    internal bool Done { get; private set; }
    internal bool Fetched { get; private set; }
    internal const string BuiltInBuild = "26C62";
    /// The macOS build of the core in use.
    internal static string ExpectedBuild = BuiltInBuild;
    internal bool Built { get; private set; }
    internal string[] Next { get; private set; } = [];
    internal BuiltImage? Image { get; private set; }

    // Used by the mock helper in `--mock` and snapshots, which never reads the registry or a disk.
    internal void SetEnvironment(EnvironmentInfo e) => Environment = e;
    internal void ForceLicense(string text,string digest) { License = text; Digest = digest; }
    internal void SetImage(BuiltImage image) => Image = image;

    internal void Read(string line, Action<JsonElement>? progress = null)
    {
        if (!line.StartsWith('{')) return;
        try {
            using var doc = JsonDocument.Parse(line);
            var e = doc.RootElement;
            switch (e.Text("event")) {
                case "limitation": Limits.Add(e.Text("text")); break;
                case "check":
                    Parts.Add(new(e.Text("item"),e.Text("name"),e.Text("status"),e.Text("detail"),e.Text("id"),e.Text("technical")));
                    break;
                case "machine": Issue = e.Text("issue"); Board = e.Text("board"); break;
                case "disk":
                    if (e.TryGetProperty("system",out var system) &&
                        system.ValueKind == JsonValueKind.False && e.TryGetProperty("number", out var n) &&
                        n.ValueKind == JsonValueKind.Number && n.TryGetUInt32(out var number))
                        Disks.Add(new(number,e.Text("model"),e.Number("size"),e.Strings("volumes"),
                            e.Text("fingerprint"),e.Text("blocked"),e.Flag("removable"),false,
                            e.Text("bus") is { Length: > 0 } bus ? bus : "USB"));
                    break;
                case "license": License = e.Text("text"); Digest = e.Text("sha256"); break;
                case "error": ErrorCode = e.Text("code"); Error = e.Text("text"); Hint = e.Text("hint"); break;
                case "probe": Environment = EnvironmentInfo.From(e); break;
                case "next": Next = e.Strings("steps"); break;
                case "image": Image = new(e.Number("size"),e.Text("digest"),Next); break;
                case "fetched": Fetched = e.Text("build") == ExpectedBuild; break;
                case "built": Built = !string.IsNullOrEmpty(e.Text("out")); break;
                case "done": Done = true; break;
                case "step" or "progress" or "warn" or "log": progress?.Invoke(e); break;
            }
        }
        catch (JsonException) { /* Ignore non-event stdout lines from older cores. */ }
    }

    internal void Require(string command, int exit, string stderr)
    {
        if (command == "license" && exit == 3 && ErrorCode == "license" && Rules.LicenseMatches(License,Digest)) return;
        if (exit != 0 || Error != "" || !Done) {
            var tail = stderr.Trim();
            if (tail.Length > 650) tail = tail[^650..];
            throw new CoreFailure(ErrorCode == "" ? "failed" : ErrorCode, Error, Hint, exit, tail);
        }
        if (command switch {
            "license" => true,
            "check" => !Parts.Any(p => p.Kind == "cpu") || !Parts.Any(p => p.Kind == "firmware"),
            "probe" => Environment == null,
            "fetch" => !Fetched || !Rules.LicenseMatches(License,Digest),
            "build" => !Built || Image is not { Valid: true } || Next.Length == 0,
            _ => false
        }) throw new CoreFailure("failed", $"The {command} step returned an incomplete response.",incomplete:true);
    }
}
