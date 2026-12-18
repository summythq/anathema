using System.Reflection;
using System.Text.Json;
using System.Text.RegularExpressions;

namespace Anathema;

/// A release worth offering. `Assets` maps asset name to download url.
internal sealed record ReleaseOffer(string Tag, string Version, string PageUrl, Dictionary<string,string> Assets);

/// The installer update rules from CONTRACT.md "Installer updates". Pure, so they are tested without a network.
internal static class Updates
{
    private static readonly Regex TagPattern = new(@"^installer-v(\d+)\.(\d+)\.(\d+)$");

    internal static string AppVersion {
        get {
            var v = typeof(Updates).Assembly.GetName().Version;
            return v == null ? "0.1.0" : $"{v.Major}.{v.Minor}.{v.Build}";
        }
    }

    internal static int[]? ParseVersion(string text)
    {
        var parts = text.Split('.');
        if (parts.Length != 3 || !parts.All(p => p.Length > 0 && p.All(char.IsAsciiDigit))) return null;
        return parts.Select(int.Parse).ToArray();
    }

    /// Number by number, so 1.10.0 is newer than 1.9.0.
    internal static int Compare(string a, string b)
    {
        var x = ParseVersion(a) ?? [0,0,0];
        var y = ParseVersion(b) ?? [0,0,0];
        for (int i = 0; i < 3; i++) if (x[i] != y[i]) return x[i].CompareTo(y[i]);
        return 0;
    }

    /// The newest release that is not a draft or prerelease and has an `installer-vX.Y.Z` tag.
    internal static ReleaseOffer? Newest(string releasesJson)
    {
        using var doc = JsonDocument.Parse(releasesJson);
        if (doc.RootElement.ValueKind != JsonValueKind.Array) return null;
        ReleaseOffer? best = null;
        foreach (var r in doc.RootElement.EnumerateArray()) {
            if (r.Flag("draft") || r.Flag("prerelease")) continue;
            var m = TagPattern.Match(r.Text("tag_name"));
            if (!m.Success) continue;
            string version = $"{m.Groups[1].Value}.{m.Groups[2].Value}.{m.Groups[3].Value}";
            if (best != null && Compare(version,best.Version) <= 0) continue;
            var assets = new Dictionary<string,string>();
            if (r.TryGetProperty("assets",out var list) && list.ValueKind == JsonValueKind.Array)
                foreach (var a in list.EnumerateArray()) assets[a.Text("name")] = a.Text("browser_download_url");
            best = new(r.Text("tag_name"),version,r.Text("html_url"),assets);
        }
        return best;
    }

    /// Offer only a newer installer version, since installing refuses anything else. A new core or assets need a
    /// version bump.
    internal static bool Offer(string appVersion, string releaseVersion, string manifestJson)
    {
        using var doc = JsonDocument.Parse(manifestJson);
        return Compare(doc.RootElement.Text("installer"),appVersion) > 0 && Compare(releaseVersion,appVersion) > 0;
    }


    /// The signed `version: X.Y.Z` first line must name the release being installed, and it must be newer than
    /// `current`, so an old signed release can't be served as an update.
    internal static bool NewerThan(string sums, string current, string release)
    {
        var first = sums.Split('\n')[0];
        if (!first.StartsWith("version: ",StringComparison.Ordinal)) return false;
        var version = first["version: ".Length..];
        var next = ParseVersion(version);
        var own = ParseVersion(current);
        return version == release && next != null && own != null && next.AsSpan().SequenceCompareTo(own) > 0;
    }

    /// `sha256sum` format, `<hex>  <asset name>`.
    internal static Dictionary<string,string> ParseSums(string text)
    {
        var map = new Dictionary<string,string>();
        foreach (var line in text.Split('\n')) {
            var m = Regex.Match(line.Trim(),@"^([0-9a-fA-F]{64})\s+\*?(.+)$");
            if (m.Success) map[m.Groups[2].Value] = m.Groups[1].Value.ToLowerInvariant();
        }
        return map;
    }
}
