using Microsoft.UI.Xaml;

namespace Anathema;

public partial class App : Application
{
    public static string[] Args = Environment.GetCommandLineArgs();
    Shell? shell;

    public App()
    {
        Log("ctor");
        AppDomain.CurrentDomain.UnhandledException += (_, e) => Log("domain " + e.ExceptionObject);
        InitializeComponent();
        Log("initialized");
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
        Log("launched");
        try
        {
            shell = new Shell();
            Log("shell built");
            shell.Activate();
            Log("activated");
        }
        catch (Exception e) { Log(e.ToString()); throw; }
    }
}
