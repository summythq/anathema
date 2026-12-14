using System.Diagnostics;
using System.Security.Cryptography;
using System.Text.Json.Nodes;
using System.Text.RegularExpressions;

namespace Anathema;

record UpdateOffer(string Tag, string Version, string ReleaseUrl, string? AssetUrl, string? SumsUrl, string? AssetName);

/// Installer self-update per apps/shared/CONTRACT.md. Every failure is silent.
static class Updater
{
    const string Api = "https://api.github.com/repos/summythq/anathema/releases?per_page=30";
    const string ReleasesPage = "https://github.com/summythq/anathema/releases";
    static readonly Regex TagRe = new(@"^installer-v(\d+)\.(\d+)\.(\d+)$");
    public static string Version = typeof(Updater).Assembly.GetName().Version is { } v ? $"{v.Major}.{v.Minor}.{v.Build}" : "0.1.0";
    public static string BundleCore = "unknown", BundleAssets = "unknown";
    public static bool MockUpdate, MockFail;
    static bool checkedThisLaunch;
    static string CachePath => Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), "Anathema", "update-check.json");

    public static void LoadBundle()
    {
        try
        {
            var n = JsonNode.Parse(File.ReadAllText(Path.Combine(AppContext.BaseDirectory, "bundle.json")));
            Version = (string?)n?["installer"] ?? Version;
            BundleCore = (string?)n?["core"] ?? "unknown";
            BundleAssets = (string?)n?["assets"] ?? "unknown";
        }
        catch { }
    }

    static (int, int, int)? Parse(string s)
    {
        var m = Regex.Match(s, @"^(\d+)\.(\d+)\.(\d+)$");
        return m.Success ? (int.Parse(m.Groups[1].Value), int.Parse(m.Groups[2].Value), int.Parse(m.Groups[3].Value)) : null;
    }

    static int Cmp((int, int, int) a, (int, int, int) b) => a.CompareTo(b);

    public static async Task<UpdateOffer?> Check()
    {
        if (MockUpdate)
            return new UpdateOffer("installer-v9.9.9", "9.9.9", ReleasesPage, "mock", "mock", "Anathema-windows-9.9.9.zip");
        try
        {
            // At most one network check per launch, results cached for 6 hours.
            try
            {
                var c = JsonNode.Parse(File.ReadAllText(CachePath));
                if (c != null && DateTime.TryParse((string?)c["time"], null, System.Globalization.DateTimeStyles.RoundtripKind, out var t)
                    && DateTime.UtcNow - t < TimeSpan.FromHours(6))
                    return c["offer"] is JsonNode o ? new UpdateOffer((string)o["Tag"]!, (string)o["Version"]!, (string)o["ReleaseUrl"]!, (string?)o["AssetUrl"], (string?)o["SumsUrl"], (string?)o["AssetName"]) : null;
            }
            catch { }
            if (checkedThisLaunch) return null;
            checkedThisLaunch = true;
            using var http = Client(5);
            var list = JsonNode.Parse(await http.GetStringAsync(Api)) as JsonArray;
            if (list == null) return null;
            UpdateOffer? offer = null;
            foreach (var rel in list)
            {
                if (rel == null || (bool?)rel["draft"] == true || (bool?)rel["prerelease"] == true) continue;
                var tag = (string?)rel["tag_name"] ?? "";
                var m = TagRe.Match(tag);
                if (!m.Success) continue;
                var ver = $"{m.Groups[1]}.{m.Groups[2]}.{m.Groups[3]}";
                var assets = rel["assets"] as JsonArray ?? new JsonArray();
                string? Find(Func<string, bool> f) => assets.Select(a => a).FirstOrDefault(a => f((string?)a?["name"] ?? ""))?["browser_download_url"]?.GetValue<string>();
                var manifestUrl = Find(n => n == "installer-manifest.json");
                if (manifestUrl == null) break;
                var man = JsonNode.Parse(await http.GetStringAsync(manifestUrl));
                var mv = (string?)man?["installer"] ?? ver;
                var mine = Parse(Version); var theirs = Parse(mv); var tagv = Parse(ver);
                if (mine == null || theirs == null || tagv == null) break;
                bool Differs(string a, string b) => a != "unknown" && b != "unknown" && a != b;
                bool newer = Cmp(theirs.Value, mine.Value) > 0
                    || ((Differs((string?)man?["core"] ?? "unknown", BundleCore) || Differs((string?)man?["assets"] ?? "unknown", BundleAssets))
                        && Cmp(tagv.Value, mine.Value) >= 0);
                if (newer)
                {
                    var name = $"Anathema-windows-{ver}.zip";
                    offer = new UpdateOffer(tag, ver, (string?)rel["html_url"] ?? ReleasesPage, Find(n => n == name), Find(n => n == "SHA256SUMS"), name);
                }
                break; // newest qualifying release only
            }
            try
            {
                Directory.CreateDirectory(Path.GetDirectoryName(CachePath)!);
                File.WriteAllText(CachePath, new JsonObject
                {
                    ["time"] = DateTime.UtcNow.ToString("o"),
                    ["offer"] = offer == null ? null : JsonNode.Parse(System.Text.Json.JsonSerializer.Serialize(offer)),
                }.ToJsonString());
            }
            catch { }
            return offer;
        }
        catch { return null; }
    }

    static HttpClient Client(int seconds)
    {
        var h = new HttpClient { Timeout = TimeSpan.FromSeconds(seconds) };
        h.DefaultRequestHeaders.UserAgent.ParseAdd($"Anathema-Installer/{Version}");
        h.DefaultRequestHeaders.Accept.ParseAdd("application/vnd.github+json");
        return h;
    }

    /// Downloads, verifies the sha256, reveals the zip. Returns a message for the user.
    /// Any failure opens the release page in the browser instead.
    public static async Task<string> Apply(UpdateOffer o)
    {
        try
        {
            if (MockUpdate)
            {
                await Task.Delay(500);
                if (MockFail) throw new Exception("mock failure");
                return "Downloaded and verified (mock).";
            }
            if (o.AssetUrl == null || o.SumsUrl == null || o.AssetName == null) throw new Exception("assets missing");
            using var http = Client(300);
            var sums = await http.GetStringAsync(o.SumsUrl);
            var bytes = await http.GetByteArrayAsync(o.AssetUrl);
            var want = sums.Split('\n').Select(l => l.Trim().Split(new[] { ' ', '*' }, StringSplitOptions.RemoveEmptyEntries))
                .FirstOrDefault(p => p.Length == 2 && p[1] == o.AssetName)?[0];
            var got = Convert.ToHexString(SHA256.HashData(bytes)).ToLowerInvariant();
            if (want == null || !string.Equals(want, got, StringComparison.OrdinalIgnoreCase)) throw new Exception("checksum mismatch");
            var dir = Environment.GetFolderPath(Environment.SpecialFolder.UserProfile);
            var path = Path.Combine(dir, "Downloads", o.AssetName);
            Directory.CreateDirectory(Path.GetDirectoryName(path)!);
            await File.WriteAllBytesAsync(path, bytes);
            Process.Start(new ProcessStartInfo("explorer.exe", $"/select,\"{path}\"") { UseShellExecute = true });
            return "Downloaded and verified. Unzip it and run the new Anathema.";
        }
        catch
        {
            try { Process.Start(new ProcessStartInfo(o.ReleaseUrl) { UseShellExecute = true }); } catch { }
            return "Could not update here. The release page is open in your browser.";
        }
    }
}
