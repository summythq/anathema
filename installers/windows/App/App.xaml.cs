using Microsoft.UI.Xaml;

namespace Anathema;

public partial class App : Application
{
    public static string[] Args = Environment.GetCommandLineArgs();
    Shell? shell;

    public App()
    {
        InitializeComponent();
        UnhandledException += (_, e) => { Log(e.Exception?.ToString() ?? e.Message); };
    }

    public static void Log(string text)
    {
        try
        {
            var dir = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), "Anathema");
            Directory.CreateDirectory(dir);
            File.AppendAllText(Path.Combine(dir, "installer.log"), $"{DateTime.Now:s} {text}\n");
        }
        catch { }
    }

    protected override void OnLaunched(LaunchActivatedEventArgs args)
    {
        try
        {
            shell = new Shell();
            shell.Activate();
        }
        catch (Exception e) { Log(e.ToString()); throw; }
    }
}
