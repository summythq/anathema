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
    string Fingerprint, string Blocked, bool Removable, bool SystemDisk)
{
    internal string Location => $"Disk {Number}   /   {Rules.GB(Size)}" +
        (Volumes.Length == 0 ? "   /   No drive letter" : "   /   " + string.Join("  ", Volumes));

    internal string Problem(long bytes)
    {
        if (SystemDisk || !Removable || !Rules.Hash(Fingerprint)) return "This device is protected.";
        if (Blocked != "") return Blocked;
        if (Size < 30_500_000_000) return "Use a drive of 32 GB or larger.";
        return Size < bytes ? "This image does not fit." : "";
    }
}

internal sealed record BuiltImage(long Size, string Digest, string[] Instructions)
{
    internal bool Valid => Size > 0 && Size % 512 == 0 && Rules.Hash(Digest);
}

internal sealed record EnvironmentInfo(long LinuxFree, long WindowsFree, long? VirtualDiskFree,
    string VirtualDiskDrive, bool SameDrive, long Cached, int Clang, bool Resume, bool Busy = false)
{
    internal const long GiB = 1L << 30;
    internal const long WorkingMinimum = 40 * GiB;
    internal const long PackageApprox = 19_000_000_000;
    internal const long OutputMinimum = 31_000_000_000;
    internal long WindowsNeed => OutputMinimum;
    internal long LinuxNeed => (Resume ? 0 : WorkingMinimum) + Math.Max(0, PackageApprox - Cached);

    internal string Problem()
    {
        if (Busy) return "Anathema is already building in WSL. Finish or cancel that build before starting another.";
        if (Clang < 17) return "Install Clang 17 or later in your default WSL 2 distribution, then check again.";
        if (LinuxFree < LinuxNeed)
            return $"The Linux workspace needs at least {Rules.GB(LinuxNeed)} free before starting.";
        if (WindowsFree < WindowsNeed)
            return $"The finished image needs about {Rules.GB(WindowsNeed)} in your Windows profile. You have {Rules.GB(WindowsFree)}.";
        if (VirtualDiskFree is long physical && physical < LinuxNeed + (SameDrive ? WindowsNeed : 0))
            return $"Your WSL drive ({VirtualDiskDrive}) has {Rules.GB(physical)} free. Allow at least {Rules.GB(LinuxNeed + (SameDrive ? WindowsNeed : 0))} there before starting.";
        return "";
    }

    internal static EnvironmentInfo From(JsonElement ev)
    {
        var profile = Path.GetPathRoot(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData))!;
        string? host = null;
        long? hostFree = null;
        try {
            using var lxss = Registry.CurrentUser.OpenSubKey(@"Software\Microsoft\Windows\CurrentVersion\Lxss");
            if (lxss?.GetValue("DefaultDistribution") is string id) {
                using var distro = lxss.OpenSubKey(id);
                if (distro?.GetValue("BasePath") is string path) {
                    if (path.StartsWith(@"\\?\", StringComparison.Ordinal)) path = path[4..];
                    host = Path.GetPathRoot(path);
                    if (!string.IsNullOrEmpty(host)) hostFree = new DriveInfo(host).AvailableFreeSpace;
                }
            }
        }
        catch (Exception e) when (e is IOException or UnauthorizedAccessException or ArgumentException) { }
        return new(ev.Number("free"), new DriveInfo(profile).AvailableFreeSpace, hostFree,
            host?.TrimEnd('\\') ?? "the WSL host", string.Equals(profile,host,StringComparison.OrdinalIgnoreCase),
            ev.Number("cached"), (int)ev.Number("clang"), ev.Flag("resume"), ev.Flag("busy"));
    }
}

internal static class Rules
{
    internal static string GB(long bytes) => $"{bytes / 1e9:0.#} GB";
    internal static bool Hash(string s) => s.Length == 64 && s.All(char.IsAsciiHexDigit);

    internal static string AccountProblem(string name, string password, string again)
    {
        if (name.Length is 0 or > 31 || !char.IsAsciiLetter(name[0]) ||
            name.Any(c => !char.IsAsciiLetterOrDigit(c) && c != '_'))
            return "Start with a letter. Use up to 31 letters, numbers or underscores.";
        if (password.EnumerateRunes().Count() < 4 || password.Any(char.IsControl))
            return "Choose a password of at least four characters without control characters.";
        if (password != again) return "The two passwords do not match.";
        return "";
    }

    internal static bool CanConfirm(UsbDrive? disk, BuiltImage? image, bool backup, string typed) =>
        backup && image is { Valid: true } && disk != null && disk.Problem(image.Size) == ""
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
    internal bool Built { get; private set; }
    internal string[] Next { get; private set; } = [];
    internal BuiltImage? Image { get; private set; }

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
                    if (e.Text("bus") == "USB" && e.TryGetProperty("system",out var system) &&
                        system.ValueKind == JsonValueKind.False && e.TryGetProperty("number", out var n) &&
                        n.ValueKind == JsonValueKind.Number && n.TryGetUInt32(out var number))
                        Disks.Add(new(number,e.Text("model"),e.Number("size"),e.Strings("volumes"),
                            e.Text("fingerprint"),e.Text("blocked"),e.Flag("removable"),false));
                    break;
                case "license": License = e.Text("text"); Digest = e.Text("sha256"); break;
                case "error": ErrorCode = e.Text("code"); Error = e.Text("text"); Hint = e.Text("hint"); break;
                case "probe": Environment = EnvironmentInfo.From(e); break;
                case "next": Next = e.Strings("steps"); break;
                case "image": Image = new(e.Number("size"),e.Text("digest"),Next); break;
                case "fetched": Fetched = e.Text("build") == "26C5056a"; break;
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
            var details = Error == "" ? stderr.Trim() : Error + (Hint == "" ? "" : "\n" + Hint);
            if (details.Length > 650) details = details[^650..];
            throw new InvalidOperationException(details.Length > 0 ? details : $"The installer stopped during {command} (exit {exit}).");
        }
        if (command switch {
            "license" => true,
            "check" => !Parts.Any(p => p.Kind == "cpu") || !Parts.Any(p => p.Kind == "firmware"),
            "probe" => Environment == null,
            "fetch" => !Fetched || !Rules.LicenseMatches(License,Digest),
            "build" => !Built || Image is not { Valid: true } || Next.Length == 0,
            _ => false
        }) throw new InvalidOperationException($"The {command} step returned an incomplete response. Please retry.");
    }
}
