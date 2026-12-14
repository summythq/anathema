using Microsoft.UI.Xaml;

namespace Anathema;

/// Command line: `--mock` uses canned data and touches nothing, `--mock-update[=fail]` replays a newer release,
/// `--snapshot DIR [--scale N]` writes one PNG per screen and state (DESIGN.md section 10).
internal sealed class AppOptions
{
    internal string? Snapshot;
    internal double? SnapshotScale;
    internal bool Mock;
    internal string? MockUpdate;
    internal bool OpenDetails;

    internal static AppOptions Parse(string[] args)
    {
        var o = new AppOptions();
        for (int i = 0; i < args.Length; i++) {
            switch (args[i]) {
                case "--snapshot" when i + 1 < args.Length: o.Snapshot = args[++i]; o.Mock = true; o.SnapshotScale ??= 1; break;
                case "--scale" when i + 1 < args.Length && double.TryParse(args[i + 1],out var s): o.SnapshotScale = s; i++; break;
                case "--mock": o.Mock = true; break;
                case "--mock-update": o.MockUpdate = "ok"; break;
                case "--mock-update=fail": o.MockUpdate = "fail"; break;
            }
        }
        return o;
    }
}

public partial class App : Application
{
    private Window? window;
    public App()
    {
        InitializeComponent();
        // A crash leaves its reason next to the temp files, for the snapshot runs and for bug reports.
        UnhandledException += (_,e) => {
            try { File.WriteAllText(Path.Combine(Path.GetTempPath(),"anathema-crash.txt"),e.Exception + "\n" + e.Message); } catch { }
        };
    }

    protected override void OnLaunched(LaunchActivatedEventArgs args)
    {
        var options = AppOptions.Parse(Environment.GetCommandLineArgs().Skip(1).ToArray());
        var w = new InstallerWindow(options);
        window = w;
        w.Activate();
        if (options.Snapshot != null) _ = w.RunSnapshots(options.Snapshot);
    }
}
