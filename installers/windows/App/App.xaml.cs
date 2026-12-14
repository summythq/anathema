using Microsoft.UI.Xaml;

namespace Anathema;

public partial class App : Application
{
    public static string[] Args = Environment.GetCommandLineArgs();
    Shell? shell;

    public App() { InitializeComponent(); }

    protected override void OnLaunched(LaunchActivatedEventArgs args)
    {
        shell = new Shell();
        shell.Activate();
    }
}
