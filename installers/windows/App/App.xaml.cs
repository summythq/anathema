using Microsoft.UI.Xaml;

namespace Anathema;

public partial class App : Application
{
    private Window? window;
    public App() => InitializeComponent();

    protected override async void OnLaunched(LaunchActivatedEventArgs args)
    {
        if (Environment.GetCommandLineArgs() is not [_, "--self-test" or "--self-test-wsl"]) {
            window = new InstallerWindow();
            window.Activate();
            return;
        }

        // Exercise the extracted WinUI package without showing a window,
        // accepting terms, fetching a package or requesting elevation.
        try {
            string[] required = [
                "anathema-bridge.exe", "anathema-beta1-linux-x86_64.tar.gz",
                "Assets/banner.png", "Assets/desktop.png", "Assets/lockscreen.webp",
                "Assets/Fonts/EBGaramondCond.ttf", "Assets/Fonts/PixelifySans-600.ttf",
                "Assets/Fonts/PixelifySans.ttf", "Assets/Fonts/MartianMono.ttf"
            ];
            foreach (var file in required) {
                var entry = new FileInfo(Path.Combine(AppContext.BaseDirectory,file));
                if (!entry.Exists || entry.Length == 0) throw new InvalidDataException("Missing resource " + file);
            }
            var installer = new InstallerWindow(false);
            window = installer;
            await installer.TestWelcome(Environment.GetCommandLineArgs()[1] == "--self-test-wsl");
            Console.WriteLine("WinUI welcome, desktop preview and helper checks passed.");
            Environment.Exit(0);
        }
        catch (Exception error) {
            Console.Error.WriteLine(error.Message);
            Environment.Exit(1);
        }
    }
}
