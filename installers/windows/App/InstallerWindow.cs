using System.Diagnostics;
using System.Runtime.InteropServices;
using Microsoft.UI;
using Microsoft.UI.Windowing;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Media;
using Windows.Graphics;
using static Anathema.Desk;

namespace Anathema;

internal sealed partial class InstallerWindow : Window
{
    private static readonly string[] Names = [
        "Welcome","Check this PC","License","Account","Download & build","Choose a USB","Confirm","Write & verify","Done"
    ];
    private static readonly string[] Headlines = [
        "macOS 27, on a PC.","Will it run here?","Apple’s terms.","Choose a login.",
        "Building the installer.","Choose a USB drive.","This erases it.","Writing the USB.","Ready to boot."
    ];

    private readonly Bridge bridge = new();
    private readonly Grid root = Rows(32,0);
    private readonly Grid desk = Columns(206,0);
    private readonly StackPanel body = Stack(13);
    private readonly StackPanel footer = Stack(13,true);
    private readonly StackPanel links = Stack(12,true);
    private readonly Grid title = new();
    private readonly StackPanel rail = Stack(0);
    private readonly TextBlock headline = Voice("",52);
    private readonly ScrollViewer scroll = new();
    private readonly Grid pane = Rows(-1,0,-1);
    private readonly Border top = new();
    private readonly TextBlock version = SystemText("Windows  /  Beta 1",14,Muted);
    private Step current;
    private CancellationTokenSource? pending;
    private bool writing, closing, preview;
    private bool otherPC;
    private Phase? hardware;
    private EnvironmentInfo? space;
    private string? licenseHash;
    private string user = "";
    private UsbDrive? selected;
    private BuiltImage? built;
    private string[] limitations = [];
    private const string Repository = "https://github.com/summythq/anathema";

    [DllImport("user32.dll")] private static extern nint GetForegroundWindow();
    [DllImport("user32.dll")] private static extern uint GetDpiForWindow(nint hwnd);

    public InstallerWindow(bool loadLimits = true)
    {
        Title = "Anathema USB Installer";
        Content = root;
        root.Background = Paint(Ground);
        var host = AppWindow;
        if (host.Presenter is OverlappedPresenter presenter) {
            presenter.IsResizable = false;
            presenter.IsMaximizable = false;
            presenter.IsMinimizable = true;
        }
        var foreground = GetForegroundWindow();
        var display = foreground == 0 ? DisplayArea.Primary :
            DisplayArea.GetFromWindowId(Win32Interop.GetWindowIdFromWindow(foreground), DisplayAreaFallback.Primary);
        var work = display.WorkArea;
        double scale = Math.Clamp(GetDpiForWindow(foreground) / 96.0,1,4);
        int width = Math.Min((int)Math.Round(982 * scale),work.Width - 24);
        int height = Math.Min((int)Math.Round(704 * scale),work.Height - 24);
        host.MoveAndResize(new RectInt32(work.X+(work.Width-width)/2,work.Y+(work.Height-height)/2,width,height));
        if (width / scale < 875) desk.ColumnDefinitions[0].Width = new GridLength(176);
        if (width / scale < 680) desk.ColumnDefinitions[0].Width = new GridLength(0);
        if (height / scale < 610) {
            headline.FontSize = 38;
            headline.LineHeight = 45;
        }
        ExtendsContentIntoTitleBar = true;
        top.Background = Paint(Ground);
        top.Child = new Grid();
        root.Put(top);
        SetTitleBar(top);
        host.TitleBar.PreferredHeightOption = TitleBarHeightOption.Standard;
        Caption(false);

        desk.Margin = width / scale >= 875 ? new(30,3,29,23) : new(15,0,15,14);
        var aside = Rows(-1,0,-1);
        var brand = Stack(10,true);
        brand.Children.Add(Mark(26));
        var name = SystemText("Anathema",21,Ink,true);
        name.VerticalAlignment=VerticalAlignment.Center;
        brand.Children.Add(name);
        brand.Margin=new(0,8,0,25);
        aside.Put(brand);
        var railScroll = new ScrollViewer { Content=rail, VerticalScrollBarVisibility=ScrollBarVisibility.Hidden };
        aside.Put(railScroll,0,1);
        aside.Put(version,0,2);
        aside.Margin=new(0,0,14,2);
        if (desk.ColumnDefinitions[0].Width.Value!=0) desk.Put(aside);
        var right = Rows(-1,0);
        headline.HorizontalAlignment = HorizontalAlignment.Right;
        headline.TextAlignment = TextAlignment.Right;
        headline.Margin = new(0,0,4,16);
        headline.TextWrapping=TextWrapping.NoWrap;
        AutomationProperties.SetHeadingLevel(headline,Microsoft.UI.Xaml.Automation.Peers.AutomationHeadingLevel.Level1);
        right.Put(headline);
        pane.Put(title);
        body.Margin = new(26,20,26,20);
        scroll.Content = body;
        scroll.VerticalScrollBarVisibility=ScrollBarVisibility.Auto;
        scroll.HorizontalScrollBarVisibility=ScrollBarVisibility.Disabled;
        pane.Put(scroll,0,1);
        var nav=Columns(0,-1);
        nav.Margin=new(20,10,18,10);
        nav.MinHeight=48;
        links.VerticalAlignment=VerticalAlignment.Center;
        footer.VerticalAlignment=VerticalAlignment.Center;
        nav.Put(links);
        nav.Put(footer,1);
        pane.Put(new Border{BorderThickness=new(0,1,0,0),BorderBrush=Paint(Line),Child=nav},0,2);
        right.Put(WindowPanel(pane),0,1);
        desk.Put(right,1);
        root.Put(desk,0,1);
        host.Closing += Closing;
        Closed += (_,_) => { closing=true; pending?.Cancel(); };
        ShowWelcome();
        if (loadLimits) _ = LoadLimits();
    }

    internal async Task TestWelcome(bool wsl)
    {
        if (current != Step.Welcome || body.Children.Count == 0 || rail.Children.Count != Names.Length)
            throw new InvalidDataException("The welcome screen is incomplete.");
        ShowPreview();
        if (previewView == null || desk.Visibility != Visibility.Collapsed)
            throw new InvalidDataException("The desktop preview is unavailable.");
        HidePreview();
        if (previewView != null || desk.Visibility != Visibility.Visible)
            throw new InvalidDataException("The step list did not return.");
        if ((await bridge.Run("limits")).Limits.Count == 0)
            throw new InvalidDataException("The hardware database is unavailable.");
        if (wsl) {
            await bridge.Run("check");
            await bridge.Run("disks");
            if ((await bridge.Run("probe")).Environment is not { LinuxFree: > 0, Clang: >= 17 })
                throw new InvalidDataException("The WSL compiler check failed.");
        }
    }

    private void Caption(bool dark)
    {
        var bar=AppWindow.TitleBar;
        bar.ButtonBackgroundColor=bar.ButtonInactiveBackgroundColor=Colors.Transparent;
        bar.ButtonForegroundColor=Color(dark ? Paper : Ink);
        bar.ButtonInactiveForegroundColor=Color(dark ? Line : Muted);
        bar.ButtonHoverBackgroundColor=Color(dark ? Ink2 : Line);
        bar.ButtonHoverForegroundColor=Color(dark ? Paper : Ink);
        top.Background=Paint(dark ? Dark : Ground);
    }

    private async void Closing(AppWindow sender,AppWindowClosingEventArgs args)
    {
        if (closing) return;
        if (writing) {
            args.Cancel=true;
            if (dialogOpen) return;
            await Dialog("Writing the USB drive",Notice("Keep the drive connected. Anathema will let you close this window after readback finishes."));
        } else if (current==Step.Build && pending!=null) {
            args.Cancel=true;
            if (dialogOpen) return;
            var cancel = await Dialog("Stop building?",Voice("The download and completed build steps can be reused when you return."),"Stop build","Keep building");
            if (cancel && pending != null) pending.Cancel();
        }
    }

    private async Task LoadLimits()
    {
        try { limitations=(await bridge.Run("limits")).Limits.ToArray(); }
        catch { limitations=[]; }
    }

    private bool dialogOpen;
    private async Task<bool> Dialog(string caption, FrameworkElement content, string primary="",string close="Close")
    {
        if (dialogOpen || closing) return false;
        dialogOpen=true;
        try {
            var dialog=new ContentDialog { XamlRoot=root.XamlRoot, Title=SystemText(caption,21,Ink,true),
                Content=content, PrimaryButtonText=primary, CloseButtonText=close,
                DefaultButton=ContentDialogButton.Close, CornerRadius=new(0), BorderThickness=new(2),
                BorderBrush=Paint(Ink), Background=Paint(Paper) };
            return await dialog.ShowAsync() == ContentDialogResult.Primary;
        } finally {dialogOpen=false;}
    }

    private void Page(Step step)
    {
        pending?.Cancel();
        pending=null;
        current=step;
        body.Children.Clear(); footer.Children.Clear(); links.Children.Clear();
        title.Children.Clear(); rail.Children.Clear();
        title.Put(Desk.Title(Names[(int)step]));
        headline.Text=Headlines[(int)step];
        scroll.ChangeView(null,0,null,true);
        for (var i=0;i<Names.Length;i++) {
            bool now = i == (int)step;
            bool past = i < (int)step;
            var item=Columns(25,0);
            item.MinHeight=37;
            item.VerticalAlignment=VerticalAlignment.Center;
            var marker = new Border {
                Width=past ? 8 : 12, Height=past ? 8 : 12, BorderThickness=new(2),
                BorderBrush=Paint(now?Ink:Muted), Background=Paint(now?Ink:past?Muted:Ground),
                HorizontalAlignment=HorizontalAlignment.Left, VerticalAlignment=VerticalAlignment.Center,
                Margin=new(past?2:0,0,0,0)
            };
            item.Put(marker);
            var text=SystemText(Names[i],16,now?Ink:Muted,now);
            text.VerticalAlignment=VerticalAlignment.Center;
            AutomationProperties.SetName(text,$"Step {i+1} of 9, {Names[i]}, {(now?"current":past?"complete":"later")}");
            item.Put(text,1);
            rail.Children.Add(item);
        }
    }

    private Button ActionButton(string text,Action click,bool primary=false,bool danger=false)
    {
        var b=Desk.Button(text,click,primary,danger);
        footer.Children.Add(primary ? Ring(b) : b);
        return b;
    }

    private void Open(string url)
    {
        try {
            if (Uri.TryCreate(url,UriKind.Absolute,out var uri) && uri.Scheme=="https" && uri.Host=="github.com")
                Process.Start(new ProcessStartInfo(uri.AbsoluteUri) { UseShellExecute=true });
        }
        catch (Exception e) { _ = Dialog("Could not open the link",Voice(e.Message)); }
    }

    private async Task Busy(Func<CancellationToken,Task> action,Action<string> failure,Action? cancelled=null)
    {
        pending?.Cancel();
        using var cts=new CancellationTokenSource();
        pending=cts;
        try { await action(cts.Token); }
        catch (OperationCanceledException) { if (!closing && pending==cts) cancelled?.Invoke(); }
        catch (Exception e) { if (!closing && pending==cts) failure(e.Message); }
        finally { if (pending==cts) pending=null; }
    }

    private void Retry(string message,Action again)
    {
        body.Children.Clear();
        body.Children.Add(Voice("This step couldn’t finish.",30));
        body.Children.Add(Notice(message));
        body.Children.Add(Desk.Button("Try again",again));
    }
}
