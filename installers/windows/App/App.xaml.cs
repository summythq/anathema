using Microsoft.UI.Xaml;

namespace Anathema;

public partial class App : Application
{
    private Window? window;
    public App() => InitializeComponent();

    protected override void OnLaunched(LaunchActivatedEventArgs args)
    {
        window = new InstallerWindow();
        window.Activate();
    }
}
