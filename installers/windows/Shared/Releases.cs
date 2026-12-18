using System.Security.Cryptography;
using System.Text.Json;
using System.Text.RegularExpressions;

namespace Anathema;

/// A published core: the Linux bundle an installer can build with instead of its built-in one.
internal sealed record CoreRelease(string Version, string MacOS, string Name, string Sha256, long Size,
    Dictionary<string,string> Assets);

internal static class Releases
{
    internal const string ManifestName = "core-manifest.json";
    internal const string InstallerManifestName = "installer-manifest.json";
    internal const string SumsName = "SHA256SUMS";
    internal const string Feed = "https://api.github.com/repos/summythq/anathema/releases?per_page=30";
    private static readonly Regex CoreTag = new(@"^core-v(\d+\.\d+\.\d+)$");
    private static readonly Regex SafeName = new(@"^[A-Za-z0-9_-][A-Za-z0-9._-]*$");
    private static readonly Regex Sha = new("^[0-9a-f]{64}$");

    /// Published `core-vX.Y.Z` releases that carry a manifest and its signature, newest first.
    internal static List<(string Version, Dictionary<string,string> Assets)> Cores(string releasesJson)
    {
        using var doc = JsonDocument.Parse(releasesJson);
        var found = new List<(string Version, Dictionary<string,string> Assets)>();
        if (doc.RootElement.ValueKind != JsonValueKind.Array) return found;
        foreach (var r in doc.RootElement.EnumerateArray()) {
            var m = CoreTag.Match(r.Text("tag_name"));
            if (!m.Success || r.Flag("draft") || r.Flag("prerelease")) continue;
            var assets = new Dictionary<string,string>();
            if (r.TryGetProperty("assets",out var list) && list.ValueKind == JsonValueKind.Array)
                foreach (var a in list.EnumerateArray()) assets[a.Text("name")] = a.Text("browser_download_url");
            if (assets.ContainsKey(ManifestName) && assets.ContainsKey(ManifestName + ".sig"))
                found.Add((m.Groups[1].Value,assets));
        }
        found.Sort((a,b) => Updates.Compare(b.Version,a.Version));
        return found;
    }

    /// Call only on a manifest whose signature was verified. Null when it does not fit its tag or this platform.
    internal static CoreRelease? Core(string manifestJson, string version, Dictionary<string,string> assets)
    {
        try {
            using var doc = JsonDocument.Parse(manifestJson);
            var root = doc.RootElement;
            if (root.Number("format") != 1 || root.Text("version") != version ||
                !root.TryGetProperty("bundles",out var bundles) || !bundles.TryGetProperty("linux-x86_64",out var b)) return null;
            string name = b.Text("name"), sha = b.Text("sha256"), macos = root.Text("macos");
            long size = (long)b.Number("size");
            if (!SafeName.IsMatch(name) || !Sha.IsMatch(sha) || !SafeName.IsMatch(macos) || size <= 0 ||
                !assets.ContainsKey(name)) return null;
            return new(version,macos,name,sha,size,assets);
        }
        catch (Exception e) when (e is JsonException or InvalidOperationException) { return null; }
    }

    /// Saves `name` and `name.sig` into `dir` and returns the text only when `verify` accepts the pair.
    /// A missing signature, a failed download or a bad signature all give null.
    internal static async Task<string?> Signed(Dictionary<string,string> assets, string name, string dir,
        Func<string,Task<byte[]>> get, Func<string,Task> verify)
    {
        if (!assets.TryGetValue(name,out var url) || !assets.TryGetValue(name + ".sig",out var sigUrl)) return null;
        try {
            Directory.CreateDirectory(dir);
            var path = Path.Combine(dir,name);
            var bytes = await get(url);
            await File.WriteAllBytesAsync(path,bytes);
            await File.WriteAllBytesAsync(path + ".sig",await get(sigUrl));
            await verify(path);
            return System.Text.Encoding.UTF8.GetString(bytes);
        }
        catch (Exception e) when (e is IOException or CoreFailure or HttpRequestException or TaskCanceledException
            or UnauthorizedAccessException or TimeoutException) { return null; }
    }

    /// An installer manifest only counts for the release whose version it names.
    internal static bool InstallerMatches(string manifestJson, string version)
    {
        using var doc = JsonDocument.Parse(manifestJson);
        return doc.RootElement.Text("installer") == version;
    }

    /// Checks `file` against the release's signed SHA256SUMS. Returns it open for reading (no writes or deletes while
    /// open). A missing or bad signature, a missing line or a different hash throws.
    internal static async Task<FileStream> SignedDownload(Dictionary<string,string> assets, string name, string file,
        string dir, Func<string,Task<byte[]>> get, Func<string,Task> verify, string current, string release)
    {
        var sums = await Signed(assets,SumsName,dir,get,verify)
            ?? throw new IOException("This update isn’t signed by Anathema.");
        if (!Updates.NewerThan(sums,current,release))
            throw new IOException("This update’s signed version doesn’t match a newer release.");
        var held = new FileStream(file,FileMode.Open,FileAccess.Read,FileShare.Read);
        var actual = Convert.ToHexString(await SHA256.HashDataAsync(held)).ToLowerInvariant();
        if (!Updates.ParseSums(sums).TryGetValue(name,out var expected) || expected != actual) {
            held.Dispose();
            throw new IOException("The download did not match its signed checksum.");
        }
        held.Position = 0;
        return held;
    }
}
