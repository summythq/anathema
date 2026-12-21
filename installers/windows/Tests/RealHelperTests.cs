using System.Diagnostics;
using System.Security.Cryptography;
using System.Text.Json;
using Anathema.Kit;
using Xunit;
using Xunit.Abstractions;

namespace Anathema.Tests;

/// <summary>
/// The controller against the real debug build of anathema-flash, using its test hooks (a fake drive that is a file and a
/// test release signed with a throwaway key). They need the environment variable ANATHEMA_FLASH to name a DEBUG
/// anathema-flash, and report themselves as skipped (by returning early with a note) when it is not set.
/// </summary>
public class RealHelperTests : IDisposable
{
    private readonly ITestOutputHelper _out;
    private readonly string _tmp;

    public RealHelperTests(ITestOutputHelper output)
    {
        _out = output;
        _tmp = Path.Combine(Path.GetTempPath(), "anathema-tests-" + Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(_tmp);
    }

    public void Dispose()
    {
        try
        {
            Directory.Delete(_tmp, recursive: true);
        }
        catch (Exception)
        {
        }
    }

    private string? Helper()
    {
        var h = Environment.GetEnvironmentVariable("ANATHEMA_FLASH");
        if (string.IsNullOrEmpty(h) || !File.Exists(h))
        {
            _out.WriteLine("SKIPPED: set ANATHEMA_FLASH to a debug build of anathema-flash to run this test.");
            return null;
        }
        return Path.GetFullPath(h);
    }

    private sealed record Release(string Dir, string TestKey, string RawSha256, long RawBytes);

    private Release MakeRelease(string helper)
    {
        var dir = Path.Combine(_tmp, "release");
        var psi = new ProcessStartInfo
        {
            FileName = helper,
            RedirectStandardOutput = true,
            RedirectStandardError = true,
            UseShellExecute = false,
            CreateNoWindow = true,
        };
        foreach (var a in new[] { "test-release", "--out", dir, "--version", "0.0.1", "--mb", "8" })
        {
            psi.ArgumentList.Add(a);
        }
        using var p = Process.Start(psi)!;
        var stdout = p.StandardOutput.ReadToEndAsync();
        var stderr = p.StandardError.ReadToEndAsync();
        Assert.True(p.WaitForExit(120_000), "test-release took too long");
        Assert.True(p.ExitCode == 0, "test-release failed: " + stderr.Result);
        var line = stdout.Result.Split('\n').Select(l => l.Trim()).Last(l => l.StartsWith("{", StringComparison.Ordinal));
        using var doc = JsonDocument.Parse(line);
        var r = doc.RootElement;
        var printed = r.TryGetProperty("dir", out var d) ? d.GetString() ?? dir : dir;
        return new Release(printed, r.GetProperty("test_key").GetString()!, r.GetProperty("raw_sha256").GetString()!, r.GetProperty("raw_bytes").GetInt64());
    }

    private Dictionary<string, string?> Env(Release rel, string disk) => new()
    {
        ["ANATHEMA_FLASH_TEST_KEY"] = rel.TestKey,
        ["ANATHEMA_FLASH_FAKE_DISK"] = disk,
        ["ANATHEMA_FLASH_BASE"] = rel.Dir,
        ["ANATHEMA_FLASH_VERSION"] = "0.0.1",
    };

    private static string FileSha(string path, long bytes)
    {
        using var fs = File.OpenRead(path);
        var buf = new byte[1 << 20];
        using var sha = SHA256.Create();
        long left = bytes;
        while (left > 0)
        {
            var n = fs.Read(buf, 0, (int)Math.Min(buf.Length, left));
            if (n <= 0)
            {
                break;
            }
            sha.TransformBlock(buf, 0, n, null, 0);
            left -= n;
        }
        sha.TransformFinalBlock(Array.Empty<byte>(), 0, 0);
        return Convert.ToHexString(sha.Hash!).ToLowerInvariant();
    }

    [Fact]
    public async Task Fetch_disks_write_through_the_controller()
    {
        var helper = Helper();
        if (helper is null)
        {
            return;
        }
        var rel = MakeRelease(helper);
        var disk = Path.Combine(_tmp, "disk.img");
        var runner = new HelperRunner(helper, Env(rel, disk));
        Assert.True(runner.SkipsElevation);

        using var c = new Controller(runner, Path.Combine(_tmp, "cache"), TimeSpan.Zero);
        await c.BeginAsync();
        Assert.True(c.Screen == Screen.ChooseDrive, "fetch failed: " + c.Problem?.Message + " " + c.Problem?.Details);
        Assert.Single(c.Drives);
        var drive = c.Drives[0];
        Assert.Equal("Test drive (file)", drive.Model);

        c.Select(drive);
        Assert.Equal(Screen.Confirm, c.Screen);
        c.SetTyped(drive.Confirm);
        Assert.True(c.CanErase);
        await c.EraseAsync();
        Assert.True(c.Screen == Screen.Done, "write failed: " + c.Problem?.Message + " " + c.Problem?.Details);

        Assert.True(File.Exists(disk));
        Assert.Equal(rel.RawSha256, FileSha(disk, rel.RawBytes));
    }

    [Fact]
    public async Task Autorun_writes_the_fake_drive()
    {
        var helper = Helper();
        if (helper is null)
        {
            return;
        }
        var rel = MakeRelease(helper);
        var disk = Path.Combine(_tmp, "auto.img");
        var log = Path.Combine(_tmp, "next.txt");
        var code = await Autorun.RunAsync(new HelperRunner(helper, Env(rel, disk)), Path.Combine(_tmp, "cache2"), log);
        Assert.True(code == 0, File.Exists(log) ? File.ReadAllText(log) : "no log");
        Assert.True(File.Exists(log));
        Assert.Equal(rel.RawSha256, FileSha(disk, rel.RawBytes));
    }
}
