using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using System.ComponentModel;
using System.Diagnostics;
using System.IO.Pipes;
using System.Text.Json.Nodes;
using System.Text.RegularExpressions;
using Windows.Graphics;
using static Anathema.Theme;

namespace Anathema;

/// The installer window: step list, content, footer. Screens are built in code, one method each.
sealed class Shell : Window
{
    static readonly string[] StepNames = { "Welcome", "Check this PC", "License", "Account", "Download and build", "Choose the stick", "Confirm", "Write and verify", "Next steps" };
    readonly TextBlock[] stepLabels = new TextBlock[9];
    readonly Border content = new() { Padding = new Thickness(28, 20, 28, 12) };
    readonly Border bannerHost = new();
    readonly Button back, next;
    readonly TextBlock footerNote = Txt("", 12, color: Dim);
    Action nextAction = () => { };
    int step;
    bool busy, writing, forceClose;
    UpdateOffer? offer; bool bannerDismissed; TextBlock? bannerStatus;

    // state across screens
    readonly string session = Guid.NewGuid().ToString("N");
    readonly List<(string Text, string? Detail)> limits = new();
    readonly List<JsonNode> checks = new();
    string? machineIssue; bool checkRan, checkRunning, otherPc;
    string licenseText = "", licenseSha = ""; bool licenseLoaded, licenseLoading; string? licenseError;
    string user = "", pass = "", pass2 = "";
    bool buildDone; ActivityView? buildActivity; BridgeResult? buildFailure; long imageSize; string imageDigest = "";
    CancellationTokenSource? buildCts;
    readonly List<Disk> disks = new(); bool showFixed, disksLoading; Disk? selected; string? disksError;
    string typed = ""; bool backup;
    bool writeDone; string? writeError; ActivityView? writeActivity;

    public Shell()
    {
        Title = "Anathema";
        Updater.LoadBundle();
        Bridge.Mock = App.Args.Contains("--mock");
        Updater.MockUpdate = App.Args.Any(a => a.StartsWith("--mock-update"));
        Updater.MockFail = App.Args.Contains("--mock-update=fail");

        back = Btn("Back", () => Go(step - 1));
        next = Btn("Next", () => nextAction(), true);

        var side = Stack(6);
        side.Padding = new Thickness(20, 24, 20, 20);
        side.Children.Add(Txt("Anathema", 22, true, Accent));
        side.Children.Add(Txt("macOS 27 on your PC", 12, color: Dim));
        side.Children.Add(new Border { Height = 18 });
        for (int i = 0; i < StepNames.Length; i++)
        {
            stepLabels[i] = Txt($"{i + 1}  {StepNames[i]}", 14, wrap: false);
            side.Children.Add(stepLabels[i]);
        }

        var footer = new Grid { Padding = new Thickness(28, 10, 28, 16) };
        footer.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(1, GridUnitType.Star) });
        footer.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });
        footerNote.Text = $"Anathema {Updater.Version}" + (Bridge.Mock ? "  (mock)" : "");
        footerNote.VerticalAlignment = VerticalAlignment.Center;
        var buttons = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 10 };
        buttons.Children.Add(back); buttons.Children.Add(next);
        Grid.SetColumn(buttons, 1);
        footer.Children.Add(footerNote); footer.Children.Add(buttons);

        var right = new Grid();
        right.RowDefinitions.Add(new RowDefinition { Height = GridLength.Auto });
        right.RowDefinitions.Add(new RowDefinition { Height = new GridLength(1, GridUnitType.Star) });
        right.RowDefinitions.Add(new RowDefinition { Height = GridLength.Auto });
        var scroll = new ScrollViewer { Content = content, VerticalScrollBarVisibility = ScrollBarVisibility.Auto };
        Grid.SetRow(scroll, 1); Grid.SetRow(footer, 2);
        right.Children.Add(bannerHost); right.Children.Add(scroll); right.Children.Add(footer);

        var root = new Grid { Background = Bg, RequestedTheme = ElementTheme.Dark };
        root.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(230) });
        root.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(1, GridUnitType.Star) });
        var sideHost = new Border { Background = Side, Child = side };
        Grid.SetColumn(right, 1);
        root.Children.Add(sideHost); root.Children.Add(right);
        Content = root;

        AppWindow.Resize(new SizeInt32(1040, 720));
        AppWindow.Closing += OnClosing;
        Go(0);
        _ = CheckUpdate();
    }

    async void OnClosing(Microsoft.UI.Windowing.AppWindow sender, Microsoft.UI.Windowing.AppWindowClosingEventArgs args)
    {
        if (forceClose || !busy) return;
        args.Cancel = true;
        var dlg = new ContentDialog
        {
            XamlRoot = Content.XamlRoot, Title = writing ? "Writing the stick" : "Build in progress",
            Content = writing ? "Closing now can leave the stick half written. " + Texts.WriteCannotCancel : "Closing stops the build. Running it again resumes where it stopped.",
            PrimaryButtonText = "Keep waiting", CloseButtonText = "Close anyway", DefaultButton = ContentDialogButton.Primary,
        };
        if (await dlg.ShowAsync() != ContentDialogResult.Primary)
        {
            forceClose = true; Bridge.KillCurrent(); buildCts?.Cancel(); Close();
        }
    }

    // ----- navigation -----
    void Go(int i)
    {
        step = Math.Clamp(i, 0, 8);
        for (int k = 0; k < stepLabels.Length; k++)
        {
            stepLabels[k].Foreground = k == step ? Text : (k < step ? Dim : Dim);
            stepLabels[k].FontWeight = k == step ? Microsoft.UI.Text.FontWeights.SemiBold : Microsoft.UI.Text.FontWeights.Normal;
            stepLabels[k].Opacity = k > step ? 0.55 : 1;
        }
        back.IsEnabled = step > 0 && !busy; back.Visibility = Visibility.Visible;
        next.IsEnabled = true; next.Content = "Next"; nextAction = () => Go(step + 1);
        var panel = Stack(12);
        panel.Children.Add(Txt(StepNames[step], 24, true));
        switch (step)
        {
            case 0: Welcome(panel); break;
            case 1: Check(panel); break;
            case 2: License(panel); break;
            case 3: Account(panel); break;
            case 4: Build(panel); break;
            case 5: Stick(panel); break;
            case 6: Confirm(panel); break;
            case 7: Write(panel); break;
            case 8: Done(panel); break;
        }
        content.Child = panel;
        ShowBanner();
    }

    // ----- update banner -----
    async Task CheckUpdate()
    {
        offer = await Updater.Check();
        ShowBanner();
    }

    void ShowBanner()
    {
        if (offer == null || bannerDismissed || busy) { bannerHost.Child = null; return; }
        var row = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 12 };
        bannerStatus = Txt(Texts.UpdateBanner, 14);
        bannerStatus.VerticalAlignment = VerticalAlignment.Center;
        row.Children.Add(bannerStatus);
        row.Children.Add(Btn("Update", async () =>
        {
            if (busy) return;
            bannerStatus!.Text = "Downloading…";
            bannerStatus.Text = await Updater.Apply(offer!);
        }, true));
        row.Children.Add(Btn("Later", () => { bannerDismissed = true; ShowBanner(); }));
        var card = Card(row);
        card.Margin = new Thickness(28, 16, 28, 0);
        bannerHost.Child = card;
    }

    void SetBusy(bool value)
    {
        busy = value;
        back.IsEnabled = step > 0 && !busy;
        if (busy) bannerHost.Child = null; else ShowBanner();
    }

    // ----- 1 welcome -----
    void Welcome(StackPanel p)
    {
        p.Children.Add(Txt(Texts.Welcome, 17));
        if (!Bridge.Mock && !File.Exists(Bridge.Exe))
            p.Children.Add(Card(Txt("A part of this app is missing. Download the installer again.", 15), Accent));
        p.Children.Add(Txt("What does not work yet", 14, true));
        var list = Stack(6);
        p.Children.Add(list);
        var link = new HyperlinkButton { Content = "Read the FAQ", NavigateUri = new Uri(Texts.FaqUrl), Padding = new Thickness(0) };
        p.Children.Add(link);
        void Fill() { list.Children.Clear(); foreach (var l in limits) list.Children.Add(Txt("•  " + l.Text, 15)); }
        Fill();
        if (limits.Count == 0)
            _ = Bridge.Run(new[] { "limits" }, n => { if ((string?)n["event"] == "limitation") { limits.Add(((string?)n["text"] ?? "", (string?)n["detail"])); if (step == 0) Fill(); } });
        _ = CheckUpdate();
    }

    // ----- 2 check -----
    void Check(StackPanel p)
    {
        var list = Stack(8); var note = Stack(10);
        var other = new CheckBox { Content = "I'm building the stick for a different PC", IsChecked = otherPc, Foreground = Text };
        p.Children.Add(list); p.Children.Add(note); p.Children.Add(other);
        bool Blocked() => checks.Any(c => ((string?)c["item"] == "cpu" || (string?)c["item"] == "firmware") && (string?)c["status"] == "unsupported");
        void Render()
        {
            list.Children.Clear(); note.Children.Clear();
            if (checkRunning) list.Children.Add(Txt("Checking this PC…", 15));
            foreach (var c in checks)
            {
                var st = (string?)c["status"] ?? "unknown";
                var (glyph, color) = st switch { "supported" => ("✓", Ok), "partial" => ("!", Warn), "unsupported" => ("✕", Accent), _ => ("?", Dim) };
                var row = new Grid { ColumnSpacing = 12 };
                row.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(24) });
                row.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(1, GridUnitType.Star) });
                var g = Txt(glyph, 16, true, color); row.Children.Add(g);
                var col = Stack(1);
                col.Children.Add(Txt($"{(string?)c["item"]}: {(string?)c["name"]}", 14, true));
                if (!string.IsNullOrWhiteSpace((string?)c["detail"])) col.Children.Add(Txt((string?)c["detail"]!, 13, color: Dim));
                Grid.SetColumn(col, 1); row.Children.Add(col);
                list.Children.Add(row);
            }
            if (Blocked())
            {
                note.Children.Add(Card(Stack(4).With(s =>
                {
                    s.Children.Add(Txt("This PC cannot run macOS 27 yet.", 14, true));
                    s.Children.Add(Txt("The processor or the firmware is not supported. You can still build the stick here for a different PC.", 14));
                }), Accent));
            }
            if (machineIssue != null)
            {
                var s = Stack(6);
                s.Children.Add(Btn("Add my hardware", () => Process.Start(new ProcessStartInfo(machineIssue!) { UseShellExecute = true })));
                s.Children.Add(Txt("Opens a GitHub issue in your browser with these parts filled in. Nothing is sent automatically, and you decide whether to post it.", 12, color: Dim));
                note.Children.Add(s);
            }
            next.IsEnabled = !checkRunning && (!Blocked() || otherPc);
        }
        other.Click += (_, _) => { otherPc = other.IsChecked == true; Render(); };
        Render();
        if (!checkRan)
        {
            checkRan = true; checkRunning = true; Render();
            _ = Task.Run(() => 0); // keep the UI thread free of work below
            _ = RunCheck(Render);
        }
    }

    async Task RunCheck(Action render)
    {
        var r = await Bridge.Run(new[] { "check" }, n =>
        {
            var ev = (string?)n["event"];
            if (ev == "check") checks.Add(n.DeepClone());
            else if (ev == "machine") machineIssue = (string?)n["issue"];
            if (step == 1) render();
        });
        checkRunning = false;
        if (!r.Ok) { checkRan = false; checks.Add(JsonNode.Parse($"{{\"item\":\"check\",\"name\":\"The check did not finish\",\"status\":\"partial\",\"detail\":{System.Text.Json.JsonSerializer.Serialize(r.Describe())}}}")!); }
        if (step == 1) render();
    }

    // ----- 3 license -----
    void License(StackPanel p)
    {
        var host = Stack(10); p.Children.Add(host);
        void Render()
        {
            host.Children.Clear();
            if (licenseError != null)
            {
                host.Children.Add(Card(Txt(licenseError, 14), Accent));
                host.Children.Add(Btn("Try again", () => { licenseError = null; licenseLoaded = false; Render(); _ = LoadLicense(Render); }));
                next.IsEnabled = false; return;
            }
            if (!licenseLoaded) { host.Children.Add(Txt("Asking Apple for its license…", 15)); next.IsEnabled = false; return; }
            host.Children.Add(Txt(Texts.LicenseIntro, 15));
            var tb = new TextBox { Text = licenseText, IsReadOnly = true, AcceptsReturn = true, TextWrapping = TextWrapping.Wrap, Height = 380, FontFamily = new Microsoft.UI.Xaml.Media.FontFamily("Consolas"), FontSize = 12 };
            ScrollViewer.SetVerticalScrollBarVisibility(tb, ScrollBarVisibility.Auto);
            host.Children.Add(tb);
            next.Content = "Agree"; next.IsEnabled = true;
            nextAction = () => Go(3);
        }
        Render();
        if (!licenseLoaded && !licenseLoading) _ = LoadLicense(Render);
    }

    async Task LoadLicense(Action render)
    {
        licenseLoading = true;
        var r = await Bridge.Run(new[] { "license", session }, n =>
        {
            if ((string?)n["event"] == "license") { licenseText = (string?)n["text"] ?? ""; licenseSha = (string?)n["sha256"] ?? ""; licenseLoaded = true; }
        });
        licenseLoading = false;
        // Exit code 3 with a license event is the expected result here, not a failure.
        if (!licenseLoaded) licenseError = r.Describe();
        if (step == 2) render();
    }

    // ----- 4 account -----
    void Account(StackPanel p)
    {
        p.Children.Add(Txt(Texts.AccountIntro, 15));
        var u = new TextBox { Header = "User name", Text = user, MaxLength = 31, Width = 320, HorizontalAlignment = HorizontalAlignment.Left };
        var a = new PasswordBox { Header = "Password", Password = pass, Width = 320, HorizontalAlignment = HorizontalAlignment.Left };
        var b = new PasswordBox { Header = "Password again", Password = pass2, Width = 320, HorizontalAlignment = HorizontalAlignment.Left };
        var msg = Txt("", 13, color: Dim);
        p.Children.Add(u); p.Children.Add(a); p.Children.Add(b); p.Children.Add(msg);
        p.Children.Add(Txt(Texts.PasswordNote, 12, color: Dim));
        string? Problem()
        {
            if (!Regex.IsMatch(u.Text, "^[A-Za-z][A-Za-z0-9_]{0,30}$")) return "Use letters, digits or _, starting with a letter.";
            if (a.Password.Length < 4) return "The password needs at least 4 characters.";
            if (a.Password != b.Password) return "The passwords do not match.";
            return null;
        }
        void Update() { user = u.Text; pass = a.Password; pass2 = b.Password; var pr = Problem(); msg.Text = (user.Length == 0 && pass.Length == 0) ? "" : pr ?? ""; next.IsEnabled = pr == null; }
        u.TextChanged += (_, _) => Update(); a.PasswordChanged += (_, _) => Update(); b.PasswordChanged += (_, _) => Update();
        Update();
        next.Content = "Build";
        nextAction = async () =>
        {
            next.IsEnabled = false; msg.Text = "Checking free disk space…";
            long free = long.MaxValue; bool resume = false;
            var r = await Bridge.Run(new[] { "probe" }, n => { if ((string?)n["event"] == "probe") { free = (long?)n["free"] ?? long.MaxValue; resume = (bool?)n["resume"] ?? false; } });
            if (!r.Ok) { msg.Text = r.Describe(); next.IsEnabled = true; return; }
            if (!resume && free < Texts.RequiredFree)
            {
                msg.Text = $"Not enough free space. Building needs {Texts.Size(Texts.RequiredFree)} free on the disk that holds your Anathema folder. This PC has {Texts.Size(free)}.";
                next.IsEnabled = true; return;
            }
            Go(4);
        };
    }

    // ----- 5 build -----
    void Build(StackPanel p)
    {
        p.Children.Add(Txt(Texts.BuildIntro, 15));
        var status = Txt("", 14, true);
        var errBox = Stack(8);
        buildActivity ??= new ActivityView();
        p.Children.Add(status); p.Children.Add(buildActivity); p.Children.Add(errBox);
        var cancel = Btn("Cancel", () => { buildCts?.Cancel(); Bridge.KillCurrent(); _ = Bridge.Run(new[] { "cancel", session }, _ => { }); });
        var retry = Btn("Run again", () => { buildActivity = new ActivityView(); buildFailure = null; Go(4); }, true);
        if (buildDone) { status.Text = Texts.BuildDone; next.Content = "Next"; nextAction = () => Go(5); buildActivity.Finish(); return; }
        if (buildFailure != null)
        {
            errBox.Children.Add(Card(Txt(buildFailure.Code == 130 ? Texts.CancelledResumes : buildFailure.Describe(), 14), Accent));
            errBox.Children.Add(retry); next.IsEnabled = false; return;
        }
        status.Text = Texts.BuildKeepAwake;
        next.IsEnabled = false;
        if (busy) { p.Children.Add(cancel); return; }
        p.Children.Add(cancel);
        _ = RunBuild(status, errBox, retry);
    }

    async Task RunBuild(TextBlock status, StackPanel errBox, Button retry)
    {
        SetBusy(true);
        buildCts = new CancellationTokenSource();
        var act = buildActivity!;
        var r = await Bridge.Run(new[] { "fetch", session, licenseSha }, act.Apply, null, buildCts.Token);
        if (r.Ok)
            r = await Bridge.Run(new[] { "build", session, user }, n =>
            {
                act.Apply(n);
                if ((string?)n["event"] == "image") { imageSize = (long?)n["size"] ?? 0; imageDigest = (string?)n["digest"] ?? ""; }
            }, pass, buildCts.Token);
        SetBusy(false);
        pass = ""; pass2 = ""; // the password only lives while the build runs
        if (r.Ok && imageSize > 0) { buildDone = true; act.Finish(); }
        else { buildFailure = r.Ok ? new BridgeResult { Code = 1, ErrText = "The build did not produce an image." } : r; act.Stop(); }
        if (step == 4) Go(4);
    }

    // ----- 6 stick -----
    void Stick(StackPanel p)
    {
        p.Children.Add(Txt(Texts.StickIntro, 15));
        var list = Stack(8); var info = Stack(6);
        var toggle = new ToggleSwitch { Header = "Show fixed disks (advanced)", IsOn = showFixed, OnContent = "On", OffContent = "Off" };
        var refresh = Btn("Refresh", () => _ = LoadDisks(Render));
        var bar = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 16 };
        bar.Children.Add(refresh); bar.Children.Add(toggle);
        p.Children.Add(bar); p.Children.Add(list); p.Children.Add(info);
        IEnumerable<Disk> Eligible() => disks.Where(d => !d.System && d.Blocked == null && d.Size >= Texts.MinStick && (d.Removable || showFixed));
        void Render()
        {
            list.Children.Clear(); info.Children.Clear();
            if (disksLoading) { list.Children.Add(Txt("Looking for disks…", 15)); next.IsEnabled = false; return; }
            if (disksError != null) { info.Children.Add(Card(Txt(disksError, 14), Accent)); next.IsEnabled = false; return; }
            var el = Eligible().ToList();
            if (el.Count == 0)
            {
                info.Children.Add(Txt("No suitable stick found", 14, true));
                info.Children.Add(Txt("Plug in a USB stick of 32 GB or more, then press Refresh.", 14, color: Dim));
            }
            if (selected != null && !el.Any(d => d.Id == selected.Id)) selected = null;
            foreach (var d in el)
            {
                var rb = new RadioButton { GroupName = "disk", IsChecked = selected?.Id == d.Id, Content = Stack(2).With(s =>
                {
                    s.Children.Add(Txt($"{d.Name}  ·  {Texts.Size(d.Size)}  ·  {(d.Removable ? "removable" : "fixed")}", 14, true));
                    s.Children.Add(Txt(d.Volumes.Length == 0 ? "No volumes" : string.Join(", ", d.Volumes), 12, color: Dim));
                }) };
                rb.Click += (_, _) => { selected = d; next.IsEnabled = true; };
                list.Children.Add(Card(rb));
            }
            next.IsEnabled = selected != null;
        }
        toggle.Toggled += (_, _) => { showFixed = toggle.IsOn; Render(); };
        nextAction = () => { typed = ""; backup = false; Go(6); };
        Render();
        if (disks.Count == 0 && !disksLoading) _ = LoadDisks(Render);
    }

    async Task LoadDisks(Action render)
    {
        disksLoading = true; disksError = null; disks.Clear(); render();
        var r = await Bridge.Run(new[] { "disks" }, n => { if ((string?)n["event"] == "disk") disks.Add(Disk.From(n)); });
        disksLoading = false;
        if (!r.Ok) disksError = r.Describe();
        if (step == 5) render();
    }

    // ----- 7 confirm -----
    void Confirm(StackPanel p)
    {
        if (selected == null) { p.Children.Add(Txt("No stick is chosen. Go back and choose one.", 16)); next.IsEnabled = false; return; }
        var d = selected;
        p.Children.Add(Card(Stack(6).With(s =>
        {
            s.Children.Add(Txt(Texts.EraseWarning, 15, true, Accent));
            s.Children.Add(Txt(d.Name, 18, true));
            s.Children.Add(Txt($"{Texts.Size(d.Size)}. On it now: " + (d.Volumes.Length == 0 ? "nothing we can read" : string.Join(", ", d.Volumes)) + ".", 14));
            s.Children.Add(Txt($"Disk: {d.Id}", 12, color: Dim));
        }), Accent));
        var tick = new CheckBox { Content = new TextBlock { Text = Texts.EraseTick, TextWrapping = TextWrapping.Wrap, Foreground = Text }, IsChecked = backup };
        p.Children.Add(tick);
        p.Children.Add(Txt(Texts.EraseType(d.Name, Texts.Size(d.Size)), 14));
        var tb = new TextBox { Text = typed, Width = 360, HorizontalAlignment = HorizontalAlignment.Left, PlaceholderText = "Type the name here" };
        p.Children.Add(tb);
        next.Content = "Erase and write";
        void Update() { backup = tick.IsChecked == true; typed = tb.Text; next.IsEnabled = backup && typed == d.Name; }
        tick.Click += (_, _) => Update(); tb.TextChanged += (_, _) => Update();
        Update();
        nextAction = () => { writeDone = false; writeError = null; writeActivity = new ActivityView(); Go(7); };
    }

    // ----- 8 write -----
    void Write(StackPanel p)
    {
        writeActivity ??= new ActivityView();
        var status = Txt("", 15, true); var errBox = Stack(8);
        p.Children.Add(status); p.Children.Add(writeActivity); p.Children.Add(errBox);
        next.IsEnabled = false;
        if (writeDone) { status.Text = Texts.WriteDone; next.IsEnabled = true; next.Content = "Next"; nextAction = () => Go(8); writeActivity.Finish(); return; }
        if (writeError != null)
        {
            errBox.Children.Add(Card(Txt(writeError, 14), Accent));
            var row = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 10 };
            row.Children.Add(Btn("Retry", () => { writeError = null; writeActivity = new ActivityView(); Go(7); }, true));
            row.Children.Add(Btn("Choose another stick", () => { writeError = null; Go(5); }));
            errBox.Children.Add(row); return;
        }
        if (busy) { status.Text = "Do not unplug the stick or quit the app."; return; }
        status.Text = "Waiting for administrator access…";
        errBox.Children.Add(Txt("Windows asks for permission so the stick can be written. Only the write is given those rights.", 14, color: Dim));
        _ = RunWrite(status);
    }

    async Task RunWrite(TextBlock status)
    {
        SetBusy(true); writing = true;
        var act = writeActivity!;
        string? fail = null;
        try
        {
            // Re-run disks right before writing. Stop if the disk changed, went away or became a system disk.
            Disk? fresh = null;
            var r0 = await Bridge.Run(new[] { "disks" }, n => { if ((string?)n["event"] == "disk") { var d = Disk.From(n); if (d.Id == selected!.Id) fresh = d; } });
            if (fresh == null || fresh.Model != selected!.Model || fresh.Size != selected.Size || fresh.System || fresh.Blocked != null)
                throw new InvalidOperationException("The stick changed or was removed. Go back and choose it again.");
            if (Bridge.Mock) { await MockBridge.Steps(act.Apply, CancellationToken.None, "write", "Writing the USB drive", 2, "bytes", 32_000_000_000); }
            else
            {
                using var server = new NamedPipeServerStream($"Anathema-{session}", PipeDirection.InOut, 1, PipeTransmissionMode.Byte, PipeOptions.Asynchronous);
                try
                {
                    Process.Start(new ProcessStartInfo(Bridge.Exe) { UseShellExecute = true, Verb = "runas", Arguments = $"write {session}", WindowStyle = ProcessWindowStyle.Hidden });
                }
                catch (Win32Exception) { throw new InvalidOperationException(Texts.AdminNeeded); }
                using var wait = new CancellationTokenSource(TimeSpan.FromMinutes(3));
                try { await server.WaitForConnectionAsync(wait.Token); }
                catch (OperationCanceledException) { throw new InvalidOperationException(Texts.AdminNeeded); }
                status.Text = "Do not unplug the stick or quit the app.";
                var req = new JsonObject
                {
                    ["number"] = fresh.Number, ["fingerprint"] = fresh.Fingerprint, ["typed"] = typed,
                    ["backup"] = backup, ["size"] = imageSize, ["digest"] = imageDigest,
                };
                var w = new StreamWriter(server) { AutoFlush = true };
                var rd = new StreamReader(server);
                await w.WriteLineAsync(req.ToJsonString());
                bool ok = false; string? line;
                while ((line = await rd.ReadLineAsync()) != null)
                {
                    JsonNode? n; try { n = JsonNode.Parse(line); } catch { continue; }
                    if (n is not JsonObject) continue;
                    var ev = (string?)n["event"];
                    if (ev == "done") ok = true;
                    else if (ev == "error") fail = (string?)n["text"] ?? "The write failed.";
                    act.Apply(n);
                }
                if (!ok && fail == null) fail = "The write stopped before it finished.";
            }
        }
        catch (Exception e) { fail = e.Message; }
        writing = false; SetBusy(false);
        if (fail == null) writeDone = true; else { writeError = fail; act.Stop(); }
        if (step == 7) Go(7);
    }

    // ----- 9 done -----
    void Done(StackPanel p)
    {
        bool storage = checks.Any(c => (string?)c["item"] == "storage" && (string?)c["status"] == "unsupported");
        var steps = Stack(10);
        int i = 1;
        foreach (var s in Texts.NextSteps(storage))
        {
            var row = new Grid { ColumnSpacing = 12 };
            row.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(32) });
            row.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(1, GridUnitType.Star) });
            row.Children.Add(Card(Txt(i.ToString(), 14, true)).With(c => { c.Padding = new Thickness(8, 3, 8, 3); c.HorizontalAlignment = HorizontalAlignment.Left; c.VerticalAlignment = VerticalAlignment.Top; }));
            var t = Txt(s, 15); Grid.SetColumn(t, 1); row.Children.Add(t);
            steps.Children.Add(row); i++;
        }
        p.Children.Add(steps);
        back.Visibility = Visibility.Collapsed;
        next.Content = "Close"; nextAction = () => { forceClose = true; Close(); };
    }
}

static class Ext
{
    public static T With<T>(this T t, Action<T> f) { f(t); return t; }
}
