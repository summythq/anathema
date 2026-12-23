using Anathema.Kit;
using Microsoft.UI.Xaml;

namespace Anathema;

public partial class App : Application
{
    private Window? _window;

    public App()
    {
        InitializeComponent();
    }

    protected override void OnLaunched(LaunchActivatedEventArgs args)
    {
        var cache = HelperLocator.DefaultCache();
        var helper = HelperLocator.Find();
        IFlashRunner? runner = helper is null ? null : new HelperRunner(helper);

        var argv = Environment.GetCommandLineArgs().Skip(1);
        if (Autorun.Requested(argv, Environment.GetEnvironmentVariable))
        {
            // Auto mode needs no window: run the whole flow on a pool thread, then leave with 0 or 1.
            var log = Environment.GetEnvironmentVariable("ANATHEMA_FLASH_AUTORUN_LOG");
            var code = Task.Run(() => Autorun.RunAsync(runner, cache, string.IsNullOrEmpty(log) ? null : log))
                .GetAwaiter().GetResult();
            Environment.Exit(code);
            return;
        }

        var controller = new Controller(runner, cache) { OfferRoom = true };
        _window = new MainWindow(controller);
        _window.Activate();
    }
}
