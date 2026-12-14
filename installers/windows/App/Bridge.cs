using System.Diagnostics;
using System.Text;
using System.Text.Json.Nodes;

namespace Anathema;

class BridgeResult
{
    public int Code;
    public string? ErrText, ErrHint;
    public string Stderr = "";
    public bool Ok => Code == 0;
    public string Describe() =>
        !string.IsNullOrWhiteSpace(ErrText) ? ErrText + (string.IsNullOrWhiteSpace(ErrHint) ? "" : " " + ErrHint)
        : $"It stopped with exit code {Code}. {Tail(Stderr)}".Trim();
    static string Tail(string s) { var t = s.Trim(); return t.Length > 300 ? t[^300..] : t; }
}

record Disk(string Id, int Number, string Model, long Size, string[] Volumes, bool Removable, bool System,
            string? Blocked, string Fingerprint)
{
    public string Name => string.IsNullOrEmpty(Model) ? Id : Model;
    public static Disk From(JsonNode n) => new(
        (string?)n["id"] ?? "", (int?)n["number"] ?? 0, (string?)n["model"] ?? "", (long?)n["size"] ?? 0,
        (n["volumes"] as JsonArray)?.Select(v => (string?)v ?? "").ToArray() ?? Array.Empty<string>(),
        (bool?)n["removable"] ?? false, (bool?)n["system"] ?? false, (string?)n["blocked"], (string?)n["fingerprint"] ?? "");
}

/// Runs bridge.exe (or the canned mock) and turns its JSON lines into callbacks.
static class Bridge
{
    public static bool Mock;
    public static string Exe => Path.Combine(AppContext.BaseDirectory, "bridge.exe");
    static Process? current;

    public static void KillCurrent()
    {
        try { current?.Kill(true); } catch { }
    }

    public static async Task<BridgeResult> Run(string[] args, Action<JsonNode> onEvent, string? stdin = null, CancellationToken ct = default)
    {
        if (Mock) return await MockBridge.Run(args, onEvent, ct);
        var res = new BridgeResult();
        if (!File.Exists(Exe)) { res.Code = 1; res.ErrText = "A part of this app is missing. Download the installer again."; return res; }
        var psi = new ProcessStartInfo(Exe)
        {
            UseShellExecute = false, CreateNoWindow = true,
            RedirectStandardOutput = true, RedirectStandardError = true, RedirectStandardInput = true,
            StandardOutputEncoding = Encoding.UTF8, StandardErrorEncoding = Encoding.UTF8,
        };
        foreach (var a in args) psi.ArgumentList.Add(a);
        using var p = new Process { StartInfo = psi };
        try { p.Start(); }
        catch (Exception e) { res.Code = 1; res.ErrText = "Could not start the helper. " + e.Message; return res; }
        current = p;
        using var reg = ct.Register(() => { try { p.Kill(true); } catch { } });
        var err = new StringBuilder();
        var errTask = Task.Run(async () => { string? l; while ((l = await p.StandardError.ReadLineAsync()) != null) err.AppendLine(l); });
        try
        {
            if (stdin != null) await p.StandardInput.WriteAsync(stdin + "\n");
            p.StandardInput.Close();
        }
        catch { }
        string? line;
        while ((line = await p.StandardOutput.ReadLineAsync()) != null)
        {
            JsonNode? n;
            try { n = JsonNode.Parse(line); } catch { continue; }
            if (n is not JsonObject) continue;
            if ((string?)n["event"] == "error") { res.ErrText = (string?)n["text"]; res.ErrHint = (string?)n["hint"]; }
            onEvent(n);
        }
        await p.WaitForExitAsync();
        await errTask;
        res.Code = p.ExitCode;
        res.Stderr = err.ToString();
        current = null;
        return res;
    }
}

/// Fake responses so the UI can be clicked through with no hardware (--mock).
static class MockBridge
{
    static JsonNode J(string s) => JsonNode.Parse(s)!;

    public static async Task<BridgeResult> Run(string[] a, Action<JsonNode> on, CancellationToken ct)
    {
        var r = new BridgeResult();
        try
        {
            switch (a[0])
            {
                case "limits":
                    foreach (var t in new[] { "Wi-Fi and Bluetooth do not work yet. Use Ethernet.", "Only some AMD and Intel processors boot.", "Graphics are not accelerated.", "Sleep and shutdown are unreliable." })
                        on(J($"{{\"event\":\"limitation\",\"text\":\"{t}\"}}"));
                    break;
                case "check":
                    await Task.Delay(500, ct);
                    foreach (var (i, n, s, d) in new[] {
                        ("cpu", "AMD Ryzen 7 5800X (mock)", "supported", "Supported."),
                        ("ram", "32 GB", "supported", "Enough memory."),
                        ("firmware", "UEFI", "supported", "UEFI boot is available."),
                        ("secure-boot", "Secure Boot on", "partial", "Turn Secure Boot off in the firmware setup."),
                        ("storage", "NVMe SSD", "supported", "Supported."),
                        ("network", "Realtek GbE", "partial", "This build does not include the optional network drivers."),
                        ("gpu", "AMD Radeon RX 6600", "supported", "Supported."),
                        ("usb", "xHCI", "supported", "Supported.") })
                    {
                        on(J($"{{\"event\":\"check\",\"item\":\"{i}\",\"name\":\"{n}\",\"status\":\"{s}\",\"detail\":\"{d}\"}}"));
                        await Task.Delay(120, ct);
                    }
                    on(J("{\"event\":\"machine\",\"board\":\"mock\",\"issue\":\"https://github.com/summythq/anathema/issues/new\"}"));
                    break;
                case "probe":
                    on(J("{\"event\":\"probe\",\"free\":120000000000,\"clang\":17,\"cached\":0,\"resume\":false}"));
                    break;
                case "license":
                    await Task.Delay(600, ct);
                    on(J("{\"event\":\"license\",\"sha256\":\"" + new string('a', 64) + "\",\"text\":\"APPLE INC. SOFTWARE LICENSE AGREEMENT FOR macOS (mock text).\\n\\nThis is a stand-in for the real license so the screen can be tested without a network.\\n\\n1. General. ...\"}"));
                    on(J("{\"event\":\"error\",\"code\":\"license\",\"text\":\"The license must be accepted.\",\"hint\":\"\"}"));
                    r.Code = 3; return r;
                case "fetch":
                    await Steps(on, ct, "fetch", "Downloading macOS from Apple", 6, "bytes", 400_000_000);
                    break;
                case "build":
                    await Steps(on, ct, "build", "Building the installer image", 8, "files", 1200);
                    on(J("{\"event\":\"image\",\"size\":32000000000,\"digest\":\"" + new string('b', 64) + "\"}"));
                    break;
                case "disks":
                    on(J("{\"event\":\"disk\",\"id\":\"disk2\",\"number\":2,\"model\":\"SanDisk Ultra\",\"size\":64000000000,\"volumes\":[\"F:\"],\"removable\":true,\"system\":false,\"bus\":\"USB\",\"blocked\":null,\"fingerprint\":\"mock\"}"));
                    on(J("{\"event\":\"disk\",\"id\":\"disk3\",\"number\":3,\"model\":\"Tiny Stick\",\"size\":16000000000,\"volumes\":[],\"removable\":true,\"system\":false,\"bus\":\"USB\",\"blocked\":\"Too small\",\"fingerprint\":\"mock2\"}"));
                    break;
                case "cancel":
                    break;
            }
            on(J("{\"event\":\"done\"}"));
        }
        catch (OperationCanceledException) { r.Code = 130; }
        return r;
    }

    public static async Task Steps(Action<JsonNode> on, CancellationToken ct, string id, string title, int n, string unit, long total)
    {
        for (int i = 0; i < n; i++)
        {
            on(J($"{{\"event\":\"step\",\"id\":\"{id}{i}\",\"title\":\"{title} ({i + 1} of {n})\"}}"));
            for (int k = 1; k <= 4; k++)
            {
                on(J($"{{\"event\":\"progress\",\"done\":{total * k / 4},\"total\":{total},\"unit\":\"{unit}\"}}"));
                await Task.Delay(120, ct);
            }
        }
    }
}
