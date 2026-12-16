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

    protected override async void OnLaunched(LaunchActivatedEventArgs args)
    {
        if (Environment.GetCommandLineArgs() is [_, "--self-test" or "--self-test-wsl"]) {
            await SelfTest(Environment.GetCommandLineArgs()[1] == "--self-test-wsl");
            return;
        }
        var options = AppOptions.Parse(Environment.GetCommandLineArgs().Skip(1).ToArray());
        var w = new InstallerWindow(options);
        window = w;
        w.Activate();
        if (options.Snapshot != null) _ = w.RunSnapshots(options.Snapshot);
    }

    /// Exercises the extracted WinUI package without showing a window, accepting terms, fetching a package
    /// or requesting elevation. Exit code 0 means every check passed.
    private async Task SelfTest(bool wsl)
    {
        try {
            string[] required = [
                "anathema-bridge.exe",
                "Assets/Art/welcome.json", "Assets/Art/mark.json",
                "Assets/Fonts/EBGaramondCond.ttf", "Assets/Fonts/PixelifySans-600.ttf",
                "Assets/Fonts/PixelifySans.ttf", "Assets/Fonts/MartianMono.ttf"
            ];
            foreach (var file in required) {
                var entry = new FileInfo(Path.Combine(AppContext.BaseDirectory,file));
                if (!entry.Exists || entry.Length == 0) throw new InvalidDataException("Missing resource " + file);
            }
            if (!File.Exists(Path.Combine(AppContext.BaseDirectory,"anathema-beta1-windows-x86_64.tar.gz")) &&
                !File.Exists(Path.Combine(AppContext.BaseDirectory,"anathema-beta1-linux-x86_64.tar.gz")))
                throw new InvalidDataException("Missing resource core bundle");
            var installer = new InstallerWindow(new AppOptions(),false);
            window = installer;
            await installer.TestWelcome(wsl);
            Console.WriteLine("WinUI welcome and helper checks passed.");
            Environment.Exit(0);
        }
        catch (Exception error) {
            Console.Error.WriteLine(error.Message);
            Environment.Exit(1);
        }
    }
}
