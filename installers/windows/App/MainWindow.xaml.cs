using System.Diagnostics;
using Anathema.Kit;
using Microsoft.UI;
using Microsoft.UI.Dispatching;
using Microsoft.UI.Windowing;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Media;
using Microsoft.UI.Xaml.Media.Imaging;
using Windows.Graphics;

namespace Anathema;

public sealed partial class MainWindow : Window
{
    private const string FaqUrl = "https://github.com/summythq/anathema/blob/main/FAQ.md";

    private static readonly string[] StepNames =
    {
        "Welcome",
        "Get the installer",
        "Choose a USB drive",
        "Confirm",
        "Write & verify",
        "Done",
    };

    private static readonly string[] Headlines =
    {
        "macOS 27, on a PC.",
        "Getting the installer.",
        "Choose a USB drive.",
        "This erases it.",
        "Writing the USB drive.",
        "Ready to boot.",
    };

    private readonly Controller _c;
    private readonly Border[] _stepMarkers = new Border[6];
    private readonly TextBlock[] _stepLabels = new TextBlock[6];
    private readonly Grid[] _stepRows = new Grid[6];
    private readonly DispatcherTimer _barTimer = new() { Interval = TimeSpan.FromMilliseconds(120) };
    private int _queued;
    private int _barOffset;
    private bool _syncing;
    private bool _detailsOpen;
    private bool _keepAwake;
    private bool _closeDialogOpen;
    private bool _reduceMotion;
    private bool _barRoom;
    private string _cardsSig = "\u0000";
    private string _nextSig = "\u0000";
    private Screen? _lastScreen;
    private bool _lastCopying;

    public MainWindow(Controller controller)
    {
        _c = controller;
        InitializeComponent();
        Title = "Anathema USB Installer";

        try
        {
            _reduceMotion = !new Windows.UI.ViewManagement.UISettings().AnimationsEnabled;
        }
        catch (Exception)
        {
            _reduceMotion = false;
        }

        VersionText.Text = "Version " + VersionString();
        BuildSteps();
        SetUpWindow();

        _barTimer.Tick += BarTimer_Tick;
        _c.Changed += OnControllerChanged;
        AppWindow.Closing += AppWindow_Closing;
        Closed += MainWindow_Closed;

        Render();
    }

    private static string VersionString()
    {
        var v = typeof(MainWindow).Assembly.GetName().Version;
        return v is null ? "0.1.2" : v.Major + "." + v.Minor + "." + v.Build;
    }

    // Window frame

    private void SetUpWindow()
    {
        ExtendsContentIntoTitleBar = true;
        SetTitleBar(DragArea);

        if (AppWindowTitleBar.IsCustomizationSupported())
        {
            var tb = AppWindow.TitleBar;
            var ink = Windows.UI.Color.FromArgb(255, 0x11, 0x11, 0x11);
            var line = Windows.UI.Color.FromArgb(255, 0xBD, 0xBD, 0xBF);
            tb.ButtonBackgroundColor = Colors.Transparent;
            tb.ButtonInactiveBackgroundColor = Colors.Transparent;
            tb.ButtonForegroundColor = ink;
            tb.ButtonInactiveForegroundColor = ink;
            tb.ButtonHoverBackgroundColor = line;
            tb.ButtonHoverForegroundColor = ink;
            tb.ButtonPressedBackgroundColor = line;
            tb.ButtonPressedForegroundColor = ink;
        }

        // 982 x 704 DIPs of content, kept inside the work area
        var hwnd = WinRT.Interop.WindowNative.GetWindowHandle(this);
        var scale = Native.ScaleForWindow(hwnd);
        var work = DisplayArea.GetFromWindowId(AppWindow.Id, DisplayAreaFallback.Primary).WorkArea;
        var w = Math.Min((int)Math.Round(982 * scale), work.Width - (int)Math.Round(24 * scale));
        var h = Math.Min((int)Math.Round(704 * scale), work.Height - (int)Math.Round(24 * scale));
        AppWindow.ResizeClient(new SizeInt32(w, h));
        var size = AppWindow.Size;
        AppWindow.Move(new PointInt32(
            work.X + Math.Max(0, (work.Width - size.Width) / 2),
            work.Y + Math.Max(0, (work.Height - size.Height) / 2)));

        if (AppWindow.Presenter is OverlappedPresenter presenter)
        {
            presenter.IsResizable = false;
            presenter.IsMaximizable = false;
        }
    }

    private void RootGrid_Loaded(object sender, RoutedEventArgs e)
    {
        SizeArt();
        if (RootGrid.XamlRoot is not null)
        {
            RootGrid.XamlRoot.Changed += (_, _) => SizeArt();
        }
    }

    /// <summary>
    /// Pixel art at a whole number of device pixels per cell (DESIGN.md section 4). The pictures come at 2, 4 and 6
    /// pixels per cell, so the image is shown at its own pixel size divided by the display scale: never resampled.
    /// </summary>
    private void SizeArt()
    {
        var scale = RootGrid.XamlRoot?.RasterizationScale ?? 1.0;
        var want = Math.Max(1, (int)Math.Round(2 * scale, MidpointRounding.AwayFromZero));
        var file = want >= 6 ? 3 : want >= 4 ? 2 : 1;
        var px = file * 2;

        MarkImage.Source = new BitmapImage(new Uri("ms-appx:///Assets/Art/mark@" + file + "x.png"));
        MarkImage.Width = 13 * px / scale;
        MarkImage.Height = 13 * px / scale;

        WelcomeImage.Source = new BitmapImage(new Uri("ms-appx:///Assets/Art/welcome@" + file + "x.png"));
        WelcomeImage.Width = 64 * px / scale;
        WelcomeImage.Height = 56 * px / scale;
    }

    // Sidebar

    private void BuildSteps()
    {
        for (var i = 0; i < StepNames.Length; i++)
        {
            var row = new Grid { Height = 37 };
            row.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(24) });
            row.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(1, GridUnitType.Star) });

            var slot = new Grid { Width = 24, Height = 37 };
            var marker = new Border
            {
                HorizontalAlignment = HorizontalAlignment.Left,
                VerticalAlignment = VerticalAlignment.Center,
            };
            slot.Children.Add(marker);
            Grid.SetColumn(slot, 0);
            row.Children.Add(slot);

            var label = new TextBlock
            {
                Text = StepNames[i],
                VerticalAlignment = VerticalAlignment.Center,
                Style = (Style)Application.Current.Resources["SysBody"],
            };
            Grid.SetColumn(label, 1);
            row.Children.Add(label);

            _stepMarkers[i] = marker;
            _stepLabels[i] = label;
            _stepRows[i] = row;
            StepList.Children.Add(row);
        }
    }

    private Brush Res(string key) => (Brush)Application.Current.Resources[key];

    private void UpdateSteps(int now)
    {
        for (var i = 0; i < StepNames.Length; i++)
        {
            var m = _stepMarkers[i];
            var l = _stepLabels[i];
            string state;
            if (i == now)
            {
                state = "current";
                m.Width = 12;
                m.Height = 12;
                m.Margin = new Thickness(0);
                m.Background = Res("InkBrush");
                m.BorderBrush = Res("InkBrush");
                m.BorderThickness = new Thickness(2);
                l.Foreground = Res("InkBrush");
                l.Style = (Style)Application.Current.Resources["SysBodyBold"];
            }
            else if (i < now)
            {
                state = "complete";
                m.Width = 8;
                m.Height = 8;
                m.Margin = new Thickness(2, 0, 0, 0);
                m.Background = Res("MutedBrush");
                m.BorderThickness = new Thickness(0);
                l.Foreground = Res("MutedBrush");
                l.Style = (Style)Application.Current.Resources["SysBody"];
            }
            else
            {
                state = "later";
                m.Width = 12;
                m.Height = 12;
                m.Margin = new Thickness(0);
                m.Background = Res("DeskBrush");
                m.BorderBrush = Res("MutedBrush");
                m.BorderThickness = new Thickness(2);
                l.Foreground = Res("MutedBrush");
                l.Style = (Style)Application.Current.Resources["SysBody"];
            }
            l.Foreground = i == now ? Res("InkBrush") : Res("MutedBrush");
            AutomationProperties_SetName(_stepRows[i], "Step " + (i + 1) + " of " + StepNames.Length + ", " + StepNames[i] + ", " + state);
        }
    }

    private static void AutomationProperties_SetName(DependencyObject o, string name) =>
        Microsoft.UI.Xaml.Automation.AutomationProperties.SetName(o, name);

    // Controller to view

    private void OnControllerChanged()
    {
        if (Interlocked.Exchange(ref _queued, 1) == 1)
        {
            return;
        }
        var ok = DispatcherQueue.TryEnqueue(() =>
        {
            Interlocked.Exchange(ref _queued, 0);
            Render();
        });
        if (!ok)
        {
            Interlocked.Exchange(ref _queued, 0);
        }
    }

    private static Visibility Vis(bool v) => v ? Visibility.Visible : Visibility.Collapsed;

    private static int Index(Screen s) => s switch
    {
        Screen.Welcome => 0,
        Screen.Fetching => 1,
        Screen.ChooseDrive => 2,
        Screen.Confirm => 3,
        Screen.Writing => 4,
        _ => 5,
    };

    private void Render()
    {
        var s = _c.Screen;
        var p = _c.Problem;
        // opened from the first screen, making room is not the end of writing a drive
        var idx = s == Screen.Room && _c.Selected is null ? 0 : Index(s);
        var changedScreen = _lastScreen != s;
        _lastScreen = s;
        var copying = _c.CopyingFor is not null;
        var changedCopy = _lastCopying != copying;
        _lastCopying = copying;

        Headline.Text = s == Screen.Room ? "Make room for macOS." : Headlines[idx];
        CaptionText.Text = s == Screen.Room ? "Make room" : StepNames[idx];
        UpdateSteps(idx);

        WelcomePanel.Visibility = Vis(s == Screen.Welcome);
        ProgressPanel.Visibility = Vis(s == Screen.Fetching || s == Screen.Writing || copying || _c.Room is { IsLooking: true } or { IsWorking: true });
        ChoosePanel.Visibility = Vis(s == Screen.ChooseDrive && !copying);
        ConfirmPanel.Visibility = Vis(s == Screen.Confirm);
        DonePanel.Visibility = Vis(s == Screen.Done);

        if (s == Screen.Room)
        {
            p = _c.Room?.Problem;
        }
        RenderProblem(s, p);
        RenderWelcome();
        RenderProgress(s, p);
        RenderChoose();
        RenderConfirm(s, changedScreen);
        RenderDone(s);
        RenderRoom();
        RenderDetails(s, p);
        RenderButtons(s, p);

        var awake = _c.IsFetching || _c.IsWriting || _c.IsCopying || _c.Room is { IsWorking: true };
        if (awake != _keepAwake)
        {
            _keepAwake = awake;
            Native.KeepAwake(awake);
        }

        if (changedScreen || changedCopy)
        {
            BodyScroll.ChangeView(null, 0, null, true);
        }
    }

    private void RenderProblem(Screen s, Problem? p)
    {
        ProblemBox.Visibility = Vis(p is not null);
        if (p is null)
        {
            return;
        }
        ProblemMessage.Text = p.Message;
        var hint = p.Hint;
        ProblemHint.Text = hint;
        ProblemHint.Visibility = Vis(hint.Length > 0);
    }

    private void RenderWelcome()
    {
        RoomLink.Visibility = Vis(_c.OfferRoom && !_c.HelperMissing);
        WelcomeNotice.Text = _c.HelperMissing
            ? "A part of this app is missing. Download the installer again."
            : "Early research software. Graphics, Wi-Fi and sound are limited. It needs an Intel 4th to 10th generation processor. AMD Ryzen is experimental. Intel 11th generation and newer do not work yet.";
    }

    private void RenderProgress(Screen s, Problem? p)
    {
        var fetching = s == Screen.Fetching;
        var writing = s == Screen.Writing;
        var copy = _c.CopyingFor;
        _barRoom = false;
        if (_c.Room is { } room && (room.IsLooking || room.IsWorking))
        {
            RenderRoomProgress(room);
            return;
        }
        if (!fetching && !writing && copy is null)
        {
            _barTimer.Stop();
            return;
        }
        var failed = p is not null;

        var drive = copy ?? (writing ? _c.Selected : null);
        DriveLine.Visibility = Vis(drive is not null);
        if (drive is { } d)
        {
            DriveLine.Text = d.DisplayName + "  /  " + Format.Bytes(d.Size) + "  /  " + d.SerialText;
        }

        var waiting = writing && !failed && _c.StepTitle.Length == 0;
        if (waiting)
        {
            StateText.Text = "Waiting for administrator access…";
            StateSub.Text = "Windows asks for your approval so the USB drive can be written. Only the write is given that access.";
        }
        else
        {
            StateText.Text = _c.StepTitle.Length > 0 ? _c.StepTitle : (writing ? "Writing…" : "Getting ready…");
            StateSub.Text = fetching
                ? "Plug in the USB drive while this runs, and keep this PC awake and plugged in."
                : "";
        }
        ProgressNote.Text = fetching
            ? "Nothing is written to your USB drive during this step. If you cancel, what was downloaded is kept."
            : copy is not null ? "The download picks up where it stopped if you cancel." : "";

        StateText.Visibility = Vis(!failed);
        StateSub.Visibility = Vis(!failed && StateSub.Text.Length > 0);
        ProgressNote.Visibility = Vis(!failed && ProgressNote.Text.Length > 0);
        ProgressText.Visibility = Vis(!failed);
        WritingWarning.Visibility = Vis(writing && !failed);

        var indeterminate = _c.ProgressTotal <= 0 && !failed;
        if (_reduceMotion && indeterminate)
        {
            ProgressText.Text = "Working…";
        }
        else if (_c.ProgressTotal > 0)
        {
            ProgressText.Text = _c.ProgressLine;
        }
        else
        {
            ProgressText.Text = "Working…";
        }

        BarFill.Fill = Res(failed ? "RedBrush" : "InkBrush");
        UpdateBar(failed);
        if (indeterminate && !_reduceMotion)
        {
            if (!_barTimer.IsEnabled)
            {
                _barTimer.Start();
            }
        }
        else
        {
            _barTimer.Stop();
        }

        AutomationProperties_SetName(BarTrack, (copy is not null ? "macOS download progress" : fetching ? "Download progress" : "Write progress") + ", " + _c.ProgressPercent + " percent");
    }

    private double BarInner() => Math.Max(0, BarTrack.ActualWidth - 8);

    private void UpdateBar(bool failed)
    {
        var inner = BarInner();
        if (!_barRoom && (_c.ProgressTotal > 0 || failed))
        {
            BarFill.Margin = new Thickness(0);
            BarFill.Width = inner * (_c.ProgressTotal > 0 ? _c.ProgressPercent : 100) / 100.0;
        }
        else
        {
            var block = inner * 0.2;
            BarFill.Width = block;
            var max = Math.Max(0, inner - block);
            if (_reduceMotion || _barOffset > max)
            {
                _barOffset = 0;
            }
            BarFill.Margin = new Thickness(_barOffset, 0, 0, 0);
        }
    }

    private void BarTimer_Tick(object? sender, object e)
    {
        _barOffset += 8;
        UpdateBar(_c.Problem is not null);
    }

    private void BarTrack_SizeChanged(object sender, SizeChangedEventArgs e)
    {
        UpdateBar(_c.Problem is not null);
    }

    private void RenderChoose()
    {
        if (_c.Screen != Screen.ChooseDrive)
        {
            return;
        }
        LookingText.Visibility = Vis(!_c.DriveListLoaded);
        NoDriveNotice.Visibility = Vis(_c.DriveListLoaded && _c.Drives.Count == 0 && _c.Alike.Count == 0);
        ChooseNotice.Visibility = Vis(_c.Notice.Length > 0);
        ChooseNoticeText.Text = _c.Notice;
        MacOption.Visibility = Vis(_c.MacOs is not null);
        if (_c.MacOs is { } m)
        {
            MacCheck.IsChecked = _c.WantsMacOs;
            MacNoteText.Text = "Downloads about " + Format.RoundBytes(m.Download) +
                               " more now. The PC you install on then doesn’t have to download macOS. Needs a drive of " +
                               Format.SoldSize(m.Drive) + " or more. By adding it you agree to ";
        }
        BuildCards();
    }

    private void BuildCards()
    {
        var sig = DriveList.Signature(_c.Drives) + "\u001e" + DriveList.Signature(_c.Alike) + (_c.WantsMacOs ? "|macos" : "");
        if (sig == _cardsSig)
        {
            return;
        }
        _cardsSig = sig;
        DriveCards.Children.Clear();
        foreach (var d in _c.Drives.Concat(_c.Alike))
        {
            var drive = d;
            var left = new StackPanel { Spacing = 2 };
            left.Children.Add(new TextBlock
            {
                Text = drive.DisplayName,
                Style = (Style)Application.Current.Resources["VoiceItem"],
            });
            left.Children.Add(new TextBlock
            {
                Text = DriveDetail(drive),
                Style = (Style)Application.Current.Resources["SysLabelInk2"],
            });
            var small = _c.TooSmall(drive) && _c.MacOs is not null;
            var why = !drive.Ok ? drive.Why
                : small ? "Use a drive of " + Format.SoldSize(_c.MacOs!.Drive) + " or larger to hold macOS too."
                : null;
            if (why is not null)
            {
                left.Children.Add(new TextBlock
                {
                    Text = why,
                    Style = (Style)Application.Current.Resources["VoiceSmall"],
                });
            }
            var right = new TextBlock
            {
                Text = why is null ? "Select" : "Unavailable",
                VerticalAlignment = VerticalAlignment.Center,
                Margin = new Thickness(16, 0, 0, 0),
                Style = (Style)Application.Current.Resources["SysBodyBold"],
            };
            var content = new Grid();
            content.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(1, GridUnitType.Star) });
            content.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });
            Grid.SetColumn(left, 0);
            Grid.SetColumn(right, 1);
            content.Children.Add(left);
            content.Children.Add(right);

            if (small)
            {
                // not a button (DESIGN.md 5.11): the card says why it cannot be used
                right.Foreground = Res("MutedBrush");
                DriveCards.Children.Add(new Border
                {
                    Background = Res("PaperBrush"),
                    BorderBrush = Res("LineBrush"),
                    BorderThickness = new Thickness(2),
                    Padding = new Thickness(14, 10, 14, 12),
                    Child = content,
                });
                continue;
            }

            var button = new Button
            {
                Style = (Style)Application.Current.Resources["CardButton"],
                Content = content,
                IsEnabled = drive.Ok,
            };
            AutomationProperties_SetName(button, drive.DisplayName + ", " + DriveDetail(drive) + (drive.Ok ? ", not selected" : ", unavailable, " + drive.Why));
            button.Click += async (_, _) => await _c.ChooseAsync(drive);
            DriveCards.Children.Add(button);
        }
    }

    private static string VolumesText(Drive d)
    {
        if (d.Volumes.Count > 0)
        {
            return string.Join(", ", d.Volumes);
        }
        if (d.Partitions > 0)
        {
            return d.Partitions + (d.Partitions == 1 ? " partition" : " partitions") + " whose names we can’t read";
        }
        return "";
    }

    private static string DriveDetail(Drive d)
    {
        var parts = new List<string> { Format.Bytes(d.Size) };
        if (d.Bus.Length > 0)
        {
            parts.Add(d.Bus.ToUpperInvariant());
        }
        parts.Add("drive " + d.Id);
        parts.Add(d.SerialText);
        var v = VolumesText(d);
        if (v.Length > 0)
        {
            parts.Add(v);
        }
        return string.Join("  /  ", parts);
    }

    private void RenderConfirm(Screen s, bool changedScreen)
    {
        if (s != Screen.Confirm || _c.Selected is not { } d)
        {
            return;
        }
        ConfirmName.Text = d.DisplayName;
        ConfirmSize.Text = Format.Bytes(d.Size) + (d.Bus.Length > 0 ? "  /  " + d.Bus.ToUpperInvariant() : "") + "  /  drive " + d.Id + "  /  " + d.SerialText;
        if (d.Volumes.Count > 0)
        {
            ConfirmVolumes.Text = "On it now: " + string.Join(", ", d.Volumes) + ".";
        }
        else if (d.Partitions > 0)
        {
            ConfirmVolumes.Text = "On it now: " + d.Partitions + (d.Partitions == 1 ? " partition whose name" : " partitions whose names") +
                                  " we can’t read. They may hold files.";
        }
        else
        {
            ConfirmVolumes.Text = "On it now: nothing we can read.";
        }
        ConfirmPrompt.Text = "Type " + d.Confirm + " to confirm you want to erase this " + Format.Bytes(d.Size) + " drive.";
        if (TypedBox.Text != _c.Typed)
        {
            _syncing = true;
            TypedBox.Text = _c.Typed;
            _syncing = false;
        }
        if (changedScreen)
        {
            TypedBox.Focus(FocusState.Programmatic);
        }
    }

    private void RenderDone(Screen s)
    {
        if (s != Screen.Done)
        {
            return;
        }
        var name = _c.Selected?.DisplayName ?? "The USB drive";
        DoneTitle.Text = name + " is written and checked.";
        var sig = string.Join("\u001f", _c.NextSteps);
        if (sig == _nextSig)
        {
            return;
        }
        _nextSig = sig;
        ShowSteps(NextList, _c.NextSteps);
    }

    private void ShowSteps(Panel list, IReadOnlyList<string> steps)
    {
        list.Children.Clear();
        var n = 0;
        foreach (var step in steps)
        {
            n++;
            var row = new Grid();
            row.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(32) });
            row.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(1, GridUnitType.Star) });
            var num = new TextBlock
            {
                Text = n.ToString("00"),
                Style = (Style)Application.Current.Resources["SysBodyBold"],
                Foreground = Res("MutedBrush"),
            };
            var text = new TextBlock
            {
                Text = step,
                Style = (Style)Application.Current.Resources["VoiceBody"],
            };
            Grid.SetColumn(text, 1);
            row.Children.Add(num);
            row.Children.Add(text);
            list.Children.Add(row);
        }
    }

    private void RenderDetails(Screen s, Problem? p)
    {
        var working = s == Screen.Fetching || s == Screen.Writing || _c.CopyingFor is not null || (s == Screen.Room && p is not null);
        var notes = working ? _c.Notes : Array.Empty<string>();
        var text = new List<string>();
        if (p is not null && p.Details.Length > 0)
        {
            text.Add(p.Details);
        }
        else
        {
            // after a failure the notes are already at the top of its details
            text.AddRange(notes);
        }
        var has = text.Count > 0 && working;
        DetailsArea.Visibility = Vis(has);
        CopyDetailsText.Text = "Copy details";
        if (!has)
        {
            return;
        }
        DetailsToggleText.Text = (_detailsOpen ? "▾ " : "▸ ") + (notes.Count > 0 ? "Details (" + notes.Count + (notes.Count == 1 ? " note)" : " notes)") : "Details");
        DetailsBox.Visibility = Vis(_detailsOpen);
        if (_detailsOpen)
        {
            DetailsBox.Text = string.Join("\n", text);
        }
    }

    private void RenderButtons(Screen s, Problem? p)
    {
        var failed = p is not null;
        var copying = _c.CopyingFor is not null;
        LookAgainButton.Visibility = Vis(s == Screen.ChooseDrive && !copying);

        // during the copy's download Cancel stays after a failure too: it is the way back to the drives
        var cancelShown = (s == Screen.Fetching && !failed) || copying;
        CancelButton.Visibility = Vis(cancelShown);
        CancelButton.IsEnabled = !_c.Cancelling;
        CancelText.Text = _c.Cancelling ? "Stopping…" : "Cancel";

        BackButton.Visibility = Vis(s == Screen.Confirm);
        BackButton.IsEnabled = !_c.Checking;

        BeginRing.Visibility = Vis(s == Screen.Welcome);
        BeginButton.IsEnabled = !_c.HelperMissing;
        BeginRing.BorderBrush = Res(BeginButton.IsEnabled ? "InkBrush" : "LineBrush");

        EraseRing.Visibility = Vis(s == Screen.Confirm);
        EraseButton.IsEnabled = _c.CanErase;
        EraseRing.BorderBrush = Res(EraseButton.IsEnabled ? "InkBrush" : "LineBrush");

        TryAgainRing.Visibility = Vis(failed);
        CloseRing.Visibility = Vis(s == Screen.Done);
        RenderRoomButtons(s);
    }

    // Input

    private async void BeginButton_Click(object sender, RoutedEventArgs e)
    {
        await _c.BeginAsync();
    }

    private void CancelButton_Click(object sender, RoutedEventArgs e)
    {
        if (_c.CopyingFor is not null)
        {
            _c.CancelCopy();
        }
        else
        {
            _c.CancelFetch();
        }
    }

    private void MacCheck_Click(object sender, RoutedEventArgs e) => _c.SetWantsMacOs(MacCheck.IsChecked == true);

    private async void LookAgain_Click(object sender, RoutedEventArgs e)
    {
        if (_c.Screen == Screen.Room && _c.Room is { } room)
        {
            await room.LookAsync();
            return;
        }
        await _c.RefreshDrivesAsync();
    }

    private void BackButton_Click(object sender, RoutedEventArgs e)
    {
        if (_c.Screen == Screen.Room)
        {
            _c.Room?.Back();
            return;
        }
        _c.BackToChoose();
    }

    private async void EraseButton_Click(object sender, RoutedEventArgs e)
    {
        await _c.EraseAsync();
    }

    private async void TryAgainButton_Click(object sender, RoutedEventArgs e)
    {
        if (_c.Screen == Screen.Room && _c.Room is { } room)
        {
            await room.TryAgainAsync();
            return;
        }
        await _c.TryAgainAsync();
    }

    private void CloseButton_Click(object sender, RoutedEventArgs e) => Close();

    private void TypedBox_TextChanged(object sender, TextChangedEventArgs e)
    {
        if (_syncing)
        {
            return;
        }
        _c.SetTyped(TypedBox.Text);
    }

    /// <summary>Everything under Details, also while they are closed.</summary>
    private void CopyDetails_Click(object sender, RoutedEventArgs e)
    {
        var lines = (_c.Screen == Screen.Room ? _c.Room?.Problem : _c.Problem) is { } p ? new List<string> { p.Details } : new List<string>(_c.Notes);
        var data = new Windows.ApplicationModel.DataTransfer.DataPackage();
        data.SetText(string.Join("\n", lines));
        Windows.ApplicationModel.DataTransfer.Clipboard.SetContent(data);
        CopyDetailsText.Text = "Copied";
    }

    private void DetailsToggle_Click(object sender, RoutedEventArgs e)
    {
        _detailsOpen = !_detailsOpen;
        Render();
    }

    private void FaqLink_Click(object sender, RoutedEventArgs e)
    {
        try
        {
            Process.Start(new ProcessStartInfo(FaqUrl) { UseShellExecute = true });
        }
        catch (Exception)
        {
            // no browser: nothing to do
        }
    }

    // Closing

    private async void AppWindow_Closing(AppWindow sender, AppWindowClosingEventArgs args)
    {
        var making = _c.Room is { IsWorking: true };
        if (!_c.IsWriting && !making)
        {
            return;
        }
        args.Cancel = true;
        if (_closeDialogOpen || Content.XamlRoot is null)
        {
            return;
        }
        _closeDialogOpen = true;
        try
        {
            var dialog = new ContentDialog
            {
                XamlRoot = Content.XamlRoot,
                RequestedTheme = ElementTheme.Light,
                Title = making ? "Windows is still working" : "The USB drive is still being written",
                Content = making
                    ? "Windows is making its drive smaller and can’t be stopped half way. Keep this window open until it finishes."
                    : "Closing now would leave it half written, and it won’t start up. Keep this window open until it finishes.",
                PrimaryButtonText = making ? "Keep waiting" : "Keep writing",
                DefaultButton = ContentDialogButton.Primary,
            };
            await dialog.ShowAsync();
        }
        finally
        {
            _closeDialogOpen = false;
        }
    }

    private void MainWindow_Closed(object sender, WindowEventArgs args)
    {
        _barTimer.Stop();
        _c.Changed -= OnControllerChanged;
        _c.Dispose();
        if (_keepAwake)
        {
            Native.KeepAwake(false);
        }
    }
}
