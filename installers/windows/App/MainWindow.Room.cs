using Anathema.Kit;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Controls.Primitives;

namespace Anathema;

/// <summary>The screens of "Make room for macOS". The rules and the words about refusals come from the helper.</summary>
public sealed partial class MainWindow
{
    private const double Gb = 1e9;
    private string _barSig = "\u0000";
    private bool _wasPlan;

    private void RenderRoom()
    {
        var room = _c.Screen == Screen.Room ? _c.Room : null;
        RoomPanel.Visibility = Vis(room is not null);
        if (room is null)
        {
            _barSig = "\u0000";
            _wasPlan = false;
            return;
        }
        var stage = room.Stage;
        RoomOfferPanel.Visibility = Vis(stage == RoomStage.Offer);
        RoomChoosePanel.Visibility = Vis(stage == RoomStage.Choose);
        RoomPlanPanel.Visibility = Vis(stage == RoomStage.Plan);
        RoomDonePanel.Visibility = Vis(stage == RoomStage.Done);
        RoomWritten.Visibility = Vis(_c.Selected is not null);
        RoomWritten.Text = (_c.Selected?.DisplayName ?? "The USB drive") + " is written and checked.";

        var sig = room.Room is { } i ? i.Volume + "|" + room.Bytes + "|" + stage : "";
        if (room.Room is { } info)
        {
            var gb = (long)(room.Bytes / Gb);
            var keeps = (long)((info.Size - room.Bytes) / Gb);
            if (stage == RoomStage.Choose)
            {
                ShowChoice(room, info, keeps, gb);
            }
            if (stage == RoomStage.Plan)
            {
                RoomPlanText.Text = "Windows keeps " + keeps + " GB. " + gb + " GB become free space. No file is deleted.";
                RoomWarning.Text = info.Warning;
                RoomWarning.Visibility = Vis(info.Warning.Length > 0);
                RecoveryText.Text = (info.BitLockerUnknown ? "Anathema couldn’t tell if this drive is encrypted." : "BitLocker is on.") + " Windows can ask for your recovery key later.";
                var tick = info.BitLockerUnknown ? "I have my recovery key, or I know this drive isn’t encrypted" : "I have my recovery key";
                RecoveryTick.Text = tick;
                AutomationProperties_SetName(RecoveryCheck, tick);
                RoomTypePrompt.Text = "Type " + info.Confirm + " to confirm.";
                BackupCheck.IsChecked = room.Backup;
                RecoveryCheck.IsChecked = room.RecoveryKey;
                RecoveryPanel.Visibility = Vis(info.BitLocker);
                if (RoomTyped.Text != room.Typed)
                {
                    _syncing = true;
                    RoomTyped.Text = room.Typed;
                    _syncing = false;
                }
            }
            if (sig != _barSig)
            {
                _barSig = sig;
                if (stage == RoomStage.Choose)
                {
                    DrawBar(RoomBar, info, info.Ok ? room.Bytes : 0, "The drive with the new free space");
                }
                if (stage == RoomStage.Plan)
                {
                    DrawBar(RoomBefore, info, 0, "The drive now");
                    DrawBar(RoomAfter, info, room.Bytes, "The drive afterwards");
                }
            }
            if (stage == RoomStage.Done)
            {
                RoomDoneTitle.Text = room.Already ? "There is room already." : "Room made.";
                RoomDoneText.Text = room.Already
                    ? (long)(room.Freed / Gb) + " GB on this drive are free, which is enough for macOS. Nothing needs to change."
                    : (long)(room.Freed / Gb) + " GB are now free. Windows did not delete any file.";
                ShowSteps(RoomNextList, room.NextSteps);
            }
        }
        if (stage == RoomStage.Plan && !_wasPlan)
        {
            BodyScroll.ChangeView(null, 0, null, true);
        }
        _wasPlan = stage == RoomStage.Plan;
    }

    private void ShowChoice(RoomFlow room, RoomInfo info, long keeps, long gb)
    {
        RoomDrive.Text = (info.Letter.Length > 0 ? "Windows drive " + info.Letter + ":" : "This PC's drive") + "  /  " + info.Model + "  /  " + Format.Bytes(info.DiskSize);
        RoomWhy.Visibility = Vis(!info.Ok);
        RoomWhyText.Text = info.Why;
        RoomWhyHint.Text = info.Hint;
        RoomAmount.Visibility = Vis(info.Ok);
        RoomSummary.Visibility = Vis(info.Ok);
        if (!info.Ok)
        {
            return;
        }
        RoomSummary.Text = "Windows keeps " + keeps + " GB. " + gb + " GB become free space for macOS.";
        RoomRange.Text = "From " + (long)(info.Least / Gb) + " GB, which macOS needs, to " + (long)(info.Most / Gb) + " GB, which Windows can give.";
        _syncing = true;
        // the largest end first: the slider holds its value inside the two
        RoomSlider.Maximum = info.Most / Gb;
        RoomSlider.Minimum = info.Least / Gb;
        RoomSlider.Value = room.Bytes / Gb;
        _syncing = false;
    }

    /// <summary>
    /// The drive as a bar: what is on it in order, the Windows part in ink, and what becomes free as a red frame.
    /// </summary>
    private void DrawBar(Grid bar, RoomInfo info, long empty, string name)
    {
        bar.Children.Clear();
        bar.ColumnDefinitions.Clear();
        AutomationProperties_SetName(bar, name);
        void Add(long size, string fill, string line, string text)
        {
            // small system partitions stay visible
            var share = Math.Max(size / (double)Math.Max(1, info.DiskSize), 0.012);
            bar.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(share, GridUnitType.Star) });
            var piece = new Border
            {
                Background = Res(fill),
                BorderBrush = Res(line),
                BorderThickness = new Thickness(2),
                Margin = new Thickness(0, 0, 2, 0),
            };
            if (text.Length > 0 && share > 0.1)
            {
                piece.Child = new TextBlock
                {
                    Text = text,
                    TextWrapping = TextWrapping.NoWrap,
                    Style = (Style)Application.Current.Resources["SysLabel"],
                    Foreground = Res(fill == "InkBrush" ? "PaperBrush" : "InkBrush"),
                    HorizontalAlignment = HorizontalAlignment.Center,
                    VerticalAlignment = VerticalAlignment.Center,
                };
            }
            Grid.SetColumn(piece, bar.ColumnDefinitions.Count - 1);
            bar.Children.Add(piece);
        }

        long at = 0;
        foreach (var part in info.Parts.OrderBy(p => p.Offset))
        {
            // less than a GB is the alignment between partitions
            if (part.Offset - at > Gb)
            {
                Add(part.Offset - at, "PaperBrush", "LineBrush", "Free");
            }
            at = part.Offset + part.Size;
            if (part.Kind == "this")
            {
                Add(part.Size - empty, "InkBrush", "InkBrush", "Windows " + (long)((part.Size - empty) / Gb) + " GB");
                if (empty > 0)
                {
                    Add(empty, "PaperBrush", "RedBrush", (long)(empty / Gb) + " GB");
                }
            }
            else if (part.Kind == "data")
            {
                Add(part.Size, "LineBrush", "LineBrush", part.Letter.Length > 0 ? part.Letter.ToUpperInvariant() + ":" : "");
            }
            else
            {
                Add(part.Size, "PaleBrush", "MutedBrush", "");
            }
        }
        if (info.DiskSize - at > Gb)
        {
            Add(info.DiskSize - at, "PaperBrush", "LineBrush", "Free");
        }
    }

    private void RenderRoomProgress(RoomFlow room)
    {
        DriveLine.Visibility = Visibility.Collapsed;
        StateText.Visibility = Visibility.Visible;
        StateText.Text = room.IsLooking ? "Looking at your drive…" : room.StepTitle.Length > 0 ? room.StepTitle + "…" : "Waiting for administrator access…";
        StateSub.Text = room.IsLooking ? "Nothing is changed by looking." : "Keep the PC on and plugged in. This can take several minutes.";
        StateSub.Visibility = Visibility.Visible;
        ProgressNote.Visibility = Visibility.Collapsed;
        ProgressText.Visibility = Visibility.Visible;
        ProgressText.Text = "Working…";
        WritingWarning.Visibility = Visibility.Collapsed;
        BarFill.Fill = Res("InkBrush");
        _barRoom = true;
        UpdateBar(false);
        if (!_reduceMotion && !_barTimer.IsEnabled)
        {
            _barTimer.Start();
        }
        AutomationProperties_SetName(BarTrack, "Working");
    }

    private void RenderRoomButtons(Screen s)
    {
        var room = s == Screen.Room ? _c.Room : null;
        var stage = room?.Stage;
        var busy = room is { IsLooking: true } or { IsWorking: true };
        var failed = room?.Problem is not null;

        BeginRing.Visibility = Vis(s == Screen.Welcome);
        NotNowButton.Visibility = Vis(room is not null && !busy && stage != RoomStage.Done && stage != RoomStage.Plan);
        MakeRoomRing.Visibility = Vis(stage == RoomStage.Offer && !failed);
        ContinueRing.Visibility = Vis(stage == RoomStage.Choose && room?.Room is { Ok: true });
        ShrinkRing.Visibility = Vis(stage == RoomStage.Plan);
        ShrinkButton.IsEnabled = room is { CanMake: true };
        ShrinkRing.BorderBrush = Res(ShrinkButton.IsEnabled ? "InkBrush" : "LineBrush");
        if (room is null)
        {
            return;
        }
        LookAgainButton.Visibility = Vis(stage == RoomStage.Choose);
        BackButton.Visibility = Vis(stage == RoomStage.Plan);
        BackButton.IsEnabled = true;
        CancelButton.Visibility = Visibility.Collapsed;
        // a plan with a declined prompt still has its own button
        TryAgainRing.Visibility = Vis(failed && stage != RoomStage.Plan);
        CloseRing.Visibility = Vis(stage == RoomStage.Done);
    }

    private void RoomLink_Click(object sender, RoutedEventArgs e) => _c.OpenRoom();

    private void NotNowButton_Click(object sender, RoutedEventArgs e) => _c.LeaveRoom();

    private async void MakeRoomButton_Click(object sender, RoutedEventArgs e)
    {
        if (_c.Room is { } room)
        {
            await room.LookAsync();
        }
    }

    private void ContinueButton_Click(object sender, RoutedEventArgs e) => _c.Room?.Continue();

    private async void ShrinkButton_Click(object sender, RoutedEventArgs e)
    {
        if (_c.Room is { } room)
        {
            await room.MakeAsync();
        }
    }

    private void RoomSlider_ValueChanged(object sender, RangeBaseValueChangedEventArgs e)
    {
        if (!_syncing)
        {
            _c.Room?.SetBytes((long)(e.NewValue * Gb));
        }
    }

    private void BackupCheck_Click(object sender, RoutedEventArgs e) => _c.Room?.SetBackup(BackupCheck.IsChecked == true);

    private void RecoveryCheck_Click(object sender, RoutedEventArgs e) => _c.Room?.SetRecoveryKey(RecoveryCheck.IsChecked == true);

    private void RoomTyped_TextChanged(object sender, TextChangedEventArgs e)
    {
        if (!_syncing)
        {
            _c.Room?.SetTyped(RoomTyped.Text);
        }
    }
}
