using System.Diagnostics;
using System.Runtime.InteropServices;
using Microsoft.UI;
using Microsoft.UI.Windowing;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Automation.Peers;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Controls.Primitives;
using Microsoft.UI.Xaml.Input;
using Microsoft.UI.Xaml.Media;
using Windows.Graphics;
using Windows.System;
using static Anathema.Desk;

namespace Anathema;

internal enum Kind { Plain, Primary, Danger }

internal sealed partial class InstallerWindow : Window
{
    private Bridge bridge;
    private readonly AppOptions options;
    private readonly Grid root = Rows(32,0);
    private readonly Grid desk = Columns(208,0);
    private readonly StackPanel body = Stack(12);
    private readonly StackPanel footer = Stack(12,true);
    private readonly StackPanel links = Stack(12,true);
    private readonly Grid title = new();
    private readonly StackPanel rail = Stack(0);
    private readonly TextBlock headline = Voice("",52);
    private readonly ContentControl headlineHost = new();
    private readonly ScrollViewer scroll = new();
    private readonly Grid pane = Rows(-1,0,-1);
    private readonly Border top = new();
    private readonly Border bannerHost = new() { Visibility = Visibility.Collapsed, Margin = new(0,0,4,8) };
    private readonly TextBlock version = SystemText("",14,Muted);
    private readonly TextBlock osLine = SystemText(Texts.OsName + Texts.Separator + "Beta 1",14,Muted);
    private Step current;
    private CancellationTokenSource? pending;
    private Task lastWork = Task.CompletedTask;
    private bool writing, closing;
    private bool otherPC;
    private Phase? hardware;
    private EnvironmentInfo? space;
    private string? licenseHash;
    private string user = "";
    private UsbDrive? selected;
    private BuiltImage? built;
    private bool showInternal;
    private string[] limitations = [];
    private bool coreMissing;
    private Button? defaultButton, escButton;
    private const string Repository = "https://github.com/summythq/anathema";

    [DllImport("user32.dll")] private static extern nint GetForegroundWindow();
    [DllImport("user32.dll")] private static extern uint GetDpiForWindow(nint hwnd);
    [DllImport("kernel32.dll")] private static extern uint SetThreadExecutionState(uint flags);

    public InstallerWindow(AppOptions options, bool loadLimits = true)
    {
        this.options = options;
        bridge = options.Mock ? new MockBridge() : new Bridge();
        Title = Texts.WindowTitle;
        ReadSettings();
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
        if (foreground == 0) scale = 1;
        SetScale(options.SnapshotScale ?? scale);
        double sizeScale = options.SnapshotScale == null ? scale : 1;
        int width = Math.Min((int)Math.Round(982 * sizeScale),work.Width - 24);
        int height = Math.Min((int)Math.Round(704 * sizeScale),work.Height - 24);
        host.MoveAndResize(new RectInt32(work.X+(work.Width-width)/2,work.Y+(work.Height-height)/2,width,height));
        double dipWidth = options.SnapshotScale != null ? 982 : width / scale;
        double dipHeight = options.SnapshotScale != null ? 704 : height / scale;
        if (dipWidth < 875 || TextScale > 1.3) desk.ColumnDefinitions[0].Width = new GridLength(176);
        if (dipWidth < 680) desk.ColumnDefinitions[0].Width = new GridLength(0);
        if (dipHeight < 610) {
            headline.FontSize = 38;
            headline.LineHeight = Math.Round(38 * 1.17 * TextScale);
        }
        ExtendsContentIntoTitleBar = true;
        top.Background = Paint(Ground);
        top.Child = new Grid();
        root.Put(top);
        SetTitleBar(top);
        host.TitleBar.PreferredHeightOption = TitleBarHeightOption.Standard;
        Caption();

        desk.Margin = dipWidth >= 875 ? new(30,3,29,23) : new(16,0,16,12);
        var aside = Rows(-1,0,-1);
        var brand = Stack(10,true);
        brand.Children.Add(PixelArt.Mark());
        var name = SystemText("Anathema",21,Ink,true);
        name.VerticalAlignment=VerticalAlignment.Center;
        brand.Children.Add(name);
        brand.Margin=new(0,8,0,24);
        AutomationProperties.SetName(brand,"Anathema");
        aside.Put(brand);
        var railScroll = new ScrollViewer { Content=rail, VerticalScrollBarVisibility=ScrollBarVisibility.Hidden, IsTabStop=false };
        AutomationProperties.SetName(rail,"Steps");
        aside.Put(railScroll,0,1);
        var foot = Stack(4);
        foot.Children.Add(osLine);
        foot.Children.Add(version);
        version.Text = "Version " + Updates.AppVersion;
        aside.Put(foot,0,2);
        aside.Margin=new(0,0,16,2);
        if (desk.ColumnDefinitions[0].Width.Value!=0) desk.Put(aside);
        var right = Rows(-1,-1,0);
        headline.HorizontalAlignment = HorizontalAlignment.Right;
        headline.TextAlignment = TextAlignment.Right;
        headline.TextWrapping=TextWrapping.NoWrap;
        headline.MaxWidth = double.PositiveInfinity;
        headlineHost.Content = headline;
        headlineHost.HorizontalAlignment = HorizontalAlignment.Right;
        headlineHost.IsTabStop = true;
        headlineHost.UseSystemFocusVisuals = false;
        headlineHost.Margin = new(0,0,4,16);
        headlineHost.Padding = new(0);
        AutomationProperties.SetHeadingLevel(headlineHost,AutomationHeadingLevel.Level1);
        right.Put(headlineHost);
        right.Put(bannerHost,0,1);
        pane.Put(title);
        body.Margin = new(24,20,24,20);
        scroll.Content = body;
        scroll.VerticalScrollBarVisibility=ScrollBarVisibility.Auto;
        scroll.HorizontalScrollBarVisibility=ScrollBarVisibility.Disabled;
        scroll.IsTabStop = false;
        pane.Put(scroll,0,1);
        var nav=Columns(0,-1);
        nav.Margin=new(20,12,16,12);
        nav.MinHeight=48;
        links.VerticalAlignment=VerticalAlignment.Center;
        footer.VerticalAlignment=VerticalAlignment.Center;
        nav.Put(links);
        nav.Put(footer,1);
        var navRule=Rule();
        navRule.VerticalAlignment=VerticalAlignment.Top;
        pane.Put(new Grid{Children={navRule,nav}},0,2);
        right.Put(WindowPanel(pane),0,2);
        desk.Put(right,1);
        root.Put(desk,0,1);
        root.KeyDown += OnKey;
        host.Closing += Closing;
        Closed += (_,_) => { closing=true; pending?.Cancel(); KeepAwake(false); };
        Activated += (_,_) => { if (root.XamlRoot != null) Watch(); };
        Content = options.SnapshotScale is double shotScale ? WrapForSnapshot(shotScale) : root;
        if (options.Snapshot == null) {
            ShowWelcome();
            if (loadLimits) {
                _ = LoadLimits();
                if (!options.Mock) _ = LoadCores();
                _ = CheckUpdates();
            }
        }
    }

    /// Headless self-test hook (App.SelfTest): the welcome screen is built, the helper answers, and with `wsl`
    /// the build check (native or WSL), the disk scan and the compiler preflight succeed. Nothing is written or downloaded.
    internal async Task TestWelcome(bool wsl)
    {
        if (current != Step.Welcome || body.Children.Count == 0 || rail.Children.Count != Texts.Names.Length)
            throw new InvalidDataException("The welcome screen is incomplete.");
        if (coreMissing) throw new InvalidDataException("The installer helper is missing.");
        if ((await bridge.Run("limits")).Limits.Count == 0)
            throw new InvalidDataException("The hardware database is unavailable.");
        if (wsl) {
            await bridge.Run("check");
            await bridge.Run("disks");
            if ((await bridge.Run("probe")).Environment is not { LinuxFree: > 0 } probed ||
                (probed.Native && probed.Clang < 17))
                throw new InvalidDataException("The build environment check failed.");
        }
    }

    private bool watching;
    private void Watch()
    {
        if (watching) return;
        watching = true;
        if (options.SnapshotScale == null) SetScale(root.XamlRoot.RasterizationScale);
        root.XamlRoot.Changed += (_,_) => { if (options.SnapshotScale == null) SetScale(root.XamlRoot.RasterizationScale); };
    }

    private void Caption()
    {
        if (HighContrast) return; // the system draws the caption buttons in its own colours
        var bar=AppWindow.TitleBar;
        bar.ButtonBackgroundColor=bar.ButtonInactiveBackgroundColor=Colors.Transparent;
        bar.ButtonForegroundColor=Color(Ink);
        bar.ButtonInactiveForegroundColor=Color(Muted);
        bar.ButtonHoverBackgroundColor=Color(Line);
        bar.ButtonHoverForegroundColor=Color(Ink);
        bar.ButtonPressedBackgroundColor=Color(Ink);
        bar.ButtonPressedForegroundColor=Color(Paper);
    }

    /// The OS is asked not to sleep for the duration of a build or a write (section 9.1).
    private void KeepAwake(bool on) => SetThreadExecutionState(on ? 0x80000001u : 0x80000000u);

    private async void Closing(AppWindow sender,AppWindowClosingEventArgs args)
    {
        if (closing) return;
        if (writing) {
            args.Cancel=true;
            if (dialogOpen) return;
            await Dialog(Texts.KeepWritingTitle,Voice(Texts.KeepWritingBody,20),(Texts.KeepWriting,true));
        } else if (current==Step.Build && pending!=null) {
            args.Cancel=true;
            if (dialogOpen) return;
            int choice = await Dialog(Texts.StopBuildingTitle,Voice(Texts.StopBuildingBody,20),
                (Texts.StopBuild,false),(Texts.KeepBuilding,true));
            if (choice == 0 && pending != null) pending.Cancel();
        }
    }

    private async Task LoadLimits()
    {
        try { limitations=(await bridge.Run("limits")).Limits.Select(l=>l.Replace("`","")).ToArray(); }
        catch (Exception e) when (e is FileNotFoundException) { coreMissing=true; limitations=[]; if (current==Step.Welcome) ShowWelcome(); }
        catch { limitations=[]; }
    }

    // Keyboard (section 6 and 9.1): Return is the primary button except on License and Confirm, Escape is Back where Back is
    // safe, F1 opens the FAQ. Tab and Space are the controls' own.
    private void OnKey(object sender, KeyRoutedEventArgs e)
    {
        if (dialogOpen) return;
        switch (e.Key) {
            case VirtualKey.Enter when e.OriginalSource is not ButtonBase && e.OriginalSource is not RadioButton:
                if (Press(defaultButton)) e.Handled = true;
                break;
            case VirtualKey.Escape:
                if (Press(escButton)) e.Handled = true;
                break;
            case VirtualKey.F1:
                Open(Repository+"/blob/main/FAQ.md");
                e.Handled = true;
                break;
        }
    }

    private static bool Press(Button? button)
    {
        if (button is not { IsEnabled: true, IsLoaded: true }) return false;
        new ButtonAutomationPeer(button).Invoke();
        return true;
    }

    internal bool dialogOpen;
    private Border? snapshotDialog;

    /// A modal dialog in the card style (5.13). The safe choice is the primary button and gets focus. Returns the
    /// index of the button pressed, or -1 when it was dismissed with Escape.
    private async Task<int> Dialog(string caption, FrameworkElement content, params (string label, bool primary)[] buttons)
    {
        if (dialogOpen || closing) return -1;
        dialogOpen = true;
        int result = -1;
        ContentDialog? dialog = null;
        var tcs = new TaskCompletionSource<int>();
        void Finish(int index) { result = index; if (dialog != null) dialog.Hide(); else CloseSnapshotDialog(); tcs.TrySetResult(index); }
        var card = DialogCard.Build(caption,content,out var safe,
            buttons.Select((b,i) => (b.label,(Action)(() => Finish(i)),b.primary)).ToArray());
        card.KeyDown += (_,e) => { if (e.Key == VirtualKey.Escape) { Finish(-1); e.Handled = true; } };
        try {
            if (options.Snapshot != null) {
                snapshotDialog = new Border { Background = Paint(Ink), Opacity = 0.4 };
                var layer = new Grid { Tag = "dialog" };
                layer.Children.Add(snapshotDialog);
                card.HorizontalAlignment = HorizontalAlignment.Center;
                card.VerticalAlignment = VerticalAlignment.Center;
                layer.Children.Add(card);
                Grid.SetRowSpan(layer,2);
                root.Children.Add(layer);
                return await tcs.Task;
            }
            dialog = new ContentDialog { XamlRoot = root.XamlRoot, Content = card, CornerRadius = new(0),
                RequestedTheme = ElementTheme.Light, Padding = new(0), IsTabStop = false };
            foreach (var key in new[]{"ContentDialogBackground","ContentDialogBorderBrush"}) dialog.Resources[key] = Clear;
            dialog.Resources["ContentDialogBorderWidth"] = new Thickness(0);
            dialog.Resources["ContentDialogPadding"] = new Thickness(0);
            dialog.Resources["ContentDialogContentMargin"] = new Thickness(0);
            dialog.Resources["ContentDialogMaxWidth"] = 700.0;
            dialog.Resources["SmokeFillColorDefault"] = Windows.UI.Color.FromArgb(0x66,0x11,0x11,0x11);
            dialog.Opened += (_,_) => safe?.Focus(FocusState.Programmatic);
            await dialog.ShowAsync();
            return result;
        } finally { dialogOpen = false; }
    }

    private void CloseSnapshotDialog()
    {
        var layer = root.Children.OfType<Grid>().FirstOrDefault(g => g.Tag as string == "dialog");
        if (layer != null) root.Children.Remove(layer);
        snapshotDialog = null;
    }

    private void Page(Step step)
    {
        pending?.Cancel();
        pending=null;
        current=step;
        defaultButton = escButton = null;
        if (options.Snapshot != null) { CloseSnapshotDialog(); dialogOpen = false; }
        body.Children.Clear(); footer.Children.Clear(); links.Children.Clear();
        title.Children.Clear(); rail.Children.Clear();
        title.Put(Desk.Title(Texts.Names[(int)step]));
        SetHeadline(Texts.Headlines[(int)step]);
        scroll.ChangeView(null,0,null,true);
        RefreshBanner();
        for (var i=0;i<Texts.Names.Length;i++) {
            bool now = i == (int)step;
            bool past = i < (int)step;
            var item=Columns(24,0);
            item.MinHeight=37;
            item.VerticalAlignment=VerticalAlignment.Center;
            // Now: 12 square, ink. Done: 8 square, muted, centred in the 12 slot. Later: 12 square, desk, 2 px muted.
            var marker = new Border {
                Width=past ? 8 : 12, Height=past ? 8 : 12, BorderThickness=new(past ? 0 : 2),
                BorderBrush=Paint(now?Ink:Muted), Background=Paint(now?Ink:past?Muted:Ground),
                HorizontalAlignment=HorizontalAlignment.Left, VerticalAlignment=VerticalAlignment.Center,
                Margin=new(past?2:0,0,0,0)
            };
            item.Put(marker);
            var text=SystemText(Texts.Names[i],16,now?Ink:Muted,now);
            text.VerticalAlignment=VerticalAlignment.Center;
            text.TextWrapping = TextWrapping.NoWrap;
            text.TextTrimming = TextTrimming.None;
            item.Put(text,1);
            AutomationProperties.SetName(item,$"Step {i+1} of 9, {Texts.Names[i]}, {(now?"current":past?"complete":"later")}");
            AutomationProperties.SetAccessibilityView(marker,AccessibilityView.Raw);
            AutomationProperties.SetAccessibilityView(text,AccessibilityView.Raw);
            rail.Children.Add(item);
        }
        // A new screen moves the screen reader to the headline, and the first Tab goes to the first control.
        if (options.Snapshot == null && root.XamlRoot != null)
            DispatcherQueue.TryEnqueue(() => { if (current == step) headlineHost.Focus(FocusState.Programmatic); });
    }

    private void SetHeadline(string text)
    {
        headline.Text = text;
        AutomationProperties.SetName(headlineHost,text);
    }

    private Button ActionButton(string text,Action click,Kind kind=Kind.Plain,bool back=false)
    {
        var b=Desk.Button(text,click,kind==Kind.Primary,kind==Kind.Danger);
        footer.Children.Add(Framed(b,kind!=Kind.Plain));
        if (kind==Kind.Primary) defaultButton=b;
        if (back) escButton=b;
        return b;
    }

    private Button FooterLink(string text,Action click)
    {
        var l=Link(text,click);
        links.Children.Add(Frame(l));
        return l;
    }

    /// A link that sits in the body (or anywhere), with its focus ring.
    private static FrameworkElement Linked(string text,Action click,out Button button)
    {
        button=Link(text,click);
        return Frame(button);
    }

    private void Open(string url)
    {
        try {
            if (Uri.TryCreate(url,UriKind.Absolute,out var uri) && uri.Scheme=="https" && uri.Host=="github.com")
                Process.Start(new ProcessStartInfo(uri.AbsoluteUri) { UseShellExecute=true });
        }
        catch (Exception) { /* The browser is not ours to fix. */ }
    }

    private async Task Busy(Func<CancellationToken,Task> action,Action<Exception> failure,Action? cancelled=null)
    {
        pending?.Cancel();
        using var cts=new CancellationTokenSource();
        pending=cts;
        var work = RunBusy(action,failure,cancelled,cts);
        lastWork = work;
        await work;
    }

    private async Task RunBusy(Func<CancellationToken,Task> action,Action<Exception> failure,Action? cancelled,CancellationTokenSource cts)
    {
        try { await action(cts.Token); }
        catch (OperationCanceledException) { if (!closing && pending==cts) cancelled?.Invoke(); }
        catch (Exception e) { if (!closing && pending==cts) failure(e); }
        finally { if (pending==cts) pending=null; }
    }

    /// A wait: what is happening, how long, and a bar that moves (5.7, 6).
    private FrameworkElement Loading(string text, string hint = Texts.FewSeconds, string? barName = null)
    {
        var s=Stack(12);
        s.Children.Add(Voice(text,24));
        var bar=new HardBar(barName ?? text);
        bar.Set(null);
        s.Children.Add(bar);
        if (hint!="") s.Children.Add(Voice(hint,18,Muted));
        return s;
    }

    /// The error panel (5.10): a warning notice with the plain message and the next step, one primary button, at most
    /// one plain button, and Details.
    private FrameworkElement ErrorPanel(UserFailure f, Action primary, (string label, Action act)? plain = null, bool focus = true)
    {
        var panel = Stack(12);
        var text = Stack(4);
        text.Children.Add(SystemText(f.Message,15,Ink,true));
        text.Children.Add(Voice(f.Todo,20,Ink2));
        panel.Children.Add(Notice(text));
        var row = Stack(16,true);
        var main = Desk.Button(f.ActionLabel,primary,true);
        row.Children.Add(Framed(main,true));
        if (plain is var (label, act)) row.Children.Add(Framed(Desk.Button(label,act),false));
        row.Margin = new(5,5,0,5);
        panel.Children.Add(row);
        if (f.Details.Length > 0) panel.Children.Add(new DetailsBox(() => f.Details,open:options.OpenDetails));
        AutomationProperties.SetName(panel,f.Message + " " + f.Todo);
        if (focus && options.Snapshot == null)
            DispatcherQueue.TryEnqueue(() => {
                main.Focus(FocusState.Programmatic);
                Announce(f.Message + " " + f.Todo);
            });
        return panel;
    }

    /// Tells the screen reader something now (errors, step changes).
    private void Announce(string text, bool important = true)
    {
        try {
            FrameworkElementAutomationPeer.FromElement(headlineHost)?.RaiseNotificationEvent(
                AutomationNotificationKind.Other,
                important ? AutomationNotificationProcessing.ImportantMostRecent : AutomationNotificationProcessing.MostRecent,
                text,"anathema-announce");
        } catch { /* Narrator not running. */ }
    }
}
