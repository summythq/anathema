using System.Diagnostics;
using System.IO.Compression;
using System.Text.Json;

namespace Anathema;

/// "Make a report" (6.9): a zip in Downloads with what this PC reported. It holds no account, drive id or raw log.
internal static class Reports
{
    /// Snapshots only: makes the next report fail so the failed state can be drawn.
    internal static bool Fail;

    internal static string Downloads()
    {
        try {
            var known = Windows.Storage.UserDataPaths.GetDefault().Downloads;
            if (!string.IsNullOrEmpty(known)) return known;
        } catch { /* fall through */ }
        return Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.UserProfile),"Downloads");
    }

    internal static string Save(Phase? hardware, BuiltImage image, string user)
    {
        var dir = Downloads();
        Directory.CreateDirectory(dir);
        var path = Path.Combine(dir,$"anathema-report-{DateTime.Now:yyyyMMdd-HHmmss}.zip");
        var report = new {
            installer = Updates.AppVersion,
            created = DateTime.UtcNow.ToString("o"),
            board = hardware?.Board ?? "",
            installerSize = image.Size,
            parts = (hardware?.Parts ?? []).Select(p => new { p.Kind, p.Name, p.Status, p.Detail, p.Id, p.Technical })
        };
        using var zip = ZipFile.Open(path,ZipArchiveMode.Create);
        var entry = zip.CreateEntry("report.json");
        using (var stream = entry.Open())
            JsonSerializer.Serialize(stream,report,new JsonSerializerOptions { WriteIndented = true });
        return path;
    }

    internal static void Reveal(string path)
    {
        try {
            var explorer = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.Windows),"explorer.exe");
            Process.Start(new ProcessStartInfo(explorer) { UseShellExecute = true, Arguments = "/select,\"" + path + "\"" });
        } catch { /* The file is saved either way. */ }
    }

    internal static string MiddleTruncate(string path, int max)
    {
        if (path.Length <= max) return path;
        int keep = (max - 1) / 2;
        return path[..keep] + "…" + path[^(max - 1 - keep)..];
    }
}
