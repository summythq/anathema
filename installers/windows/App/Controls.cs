using System.Runtime.InteropServices.WindowsRuntime;
using System.Text.Json;
using Microsoft.UI.Dispatching;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Automation.Peers;
using Microsoft.UI.Xaml.Automation.Provider;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Markup;
using Microsoft.UI.Xaml.Media;
using Microsoft.UI.Xaml.Media.Imaging;
using static Anathema.Desk;

namespace Anathema;

/// A grid of palette letters from `apps/shared/art/*.json` (section 4). The artwork is data, never redrawn by hand.
internal sealed class ArtGrid
{
    internal int Width { get; }
    internal int Height { get; }
    private readonly string[] rows;
    private readonly Dictionary<char,uint> palette = new();

    private ArtGrid(JsonElement root)
    {
        Width = root.GetProperty("width").GetInt32();
        Height = root.GetProperty("height").GetInt32();
        rows = root.GetProperty("rows").EnumerateArray().Select(r => r.GetString() ?? "").ToArray();
        foreach (var entry in root.GetProperty("palette").EnumerateObject())
            palette[entry.Name[0]] = Convert.ToUInt32(entry.Value.GetString()!.TrimStart('#'),16);
    }

    internal static ArtGrid Load(string name)
    {
        using var doc = JsonDocument.Parse(File.ReadAllText(Path.Combine(AppContext.BaseDirectory,"Assets","Art",name + ".json")));
        return new ArtGrid(doc.RootElement);
    }

    /// BGRA, premultiplied, `cell` x `cell` device pixels per grid cell. Nearest neighbour only.
    internal byte[] Pixels(int cell)
    {
        int stride = Width * cell * 4;
        var data = new byte[stride * Height * cell];
        for (int y = 0; y < Height; y++) {
            for (int x = 0; x < Width; x++) {
                char letter = x < rows[y].Length ? rows[y][x] : '.';
                if (!palette.TryGetValue(letter,out var rgb)) continue;
                var c = Tone(rgb);
                for (int dy = 0; dy < cell; dy++) {
                    int at = ((y * cell + dy) * Width + x) * cell * 4;
                    for (int dx = 0; dx < cell; dx++, at += 4) {
                        data[at] = c.B; data[at + 1] = c.G; data[at + 2] = c.R; data[at + 3] = 255;
                    }
                }
            }
        }
        return data;
    }
}

/// Pixel art at a whole number of device pixels per cell: `max(1, round(2 x display scale))` (section 4).
/// It re-renders when the window moves to a monitor with another scale.
internal static class PixelArt
{
    private static Border Make(ArtGrid grid, double dipsPerCell, string? name)
    {
        var image = new Image { Stretch = Microsoft.UI.Xaml.Media.Stretch.Fill };
        var box = new Border { Child = image, HorizontalAlignment = HorizontalAlignment.Left, UseLayoutRounding = true };
        if (name == null) AutomationProperties.SetAccessibilityView(box,AccessibilityView.Raw);
        else AutomationProperties.SetName(box,name);
        void Render()
        {
            int cell = Math.Max(1,(int)Math.Round(dipsPerCell * Scale));
            var bitmap = new WriteableBitmap(grid.Width * cell,grid.Height * cell);
            grid.Pixels(cell).CopyTo(0,bitmap.PixelBuffer,0,grid.Width * cell * grid.Height * cell * 4);
            bitmap.Invalidate();
            image.Source = bitmap;
            box.Width = grid.Width * cell / Scale;
            box.Height = grid.Height * cell / Scale;
        }
        Render();
        box.Loaded += (_,_) => { Render(); ScaleChanged += Render; };
        box.Unloaded += (_,_) => ScaleChanged -= Render;
        return box;
    }

    internal static Border Mark(double dipsPerCell = 2) => Make(ArtGrid.Load("mark"),dipsPerCell,null);
    internal static Border Computer() => Make(ArtGrid.Load("welcome"),2,"A desktop computer and a red USB drive");
}

/// The hard 24 px bar (5.7) with the stepping indeterminate block (2.6). Narrator gets a name and a value, but the value
/// only moves every 10 percent.
internal sealed class HardBar : Grid
{
    private readonly Border fill = new() { HorizontalAlignment = HorizontalAlignment.Left, Width = 0 };
    private readonly Border block = new() { HorizontalAlignment = HorizontalAlignment.Left, Visibility = Visibility.Collapsed };
    private readonly Grid clip = new();
    private readonly DispatcherTimer timer = new() { Interval = TimeSpan.FromMilliseconds(120) };
    private double? fraction;
    private bool failed, stepping;
    private double offset;
    internal int SpokenValue { get; private set; }

    internal HardBar(string name)
    {
        Height = 24; HorizontalAlignment = HorizontalAlignment.Stretch; MaxWidth = 640;
        Background = Paint(Paper);
        BorderBrush = Paint(Ink);
        fill.Background = Paint(Ink);
        block.Background = Paint(Ink);
        var inner = new Border { BorderBrush = Paint(Ink), BorderThickness = new(2), Background = Paint(Paper), Child = clip };
        clip.Children.Add(fill);
        clip.Children.Add(block);
        Children.Add(inner);
        AutomationProperties.SetName(this,name);
        clip.SizeChanged += (_,_) => {
            clip.Clip = new RectangleGeometry { Rect = new(0,0,clip.ActualWidth,clip.ActualHeight) };
            Layout();
        };
        timer.Tick += (_,_) => Step();
        Unloaded += (_,_) => timer.Stop();
    }

    protected override AutomationPeer OnCreateAutomationPeer() => new BarPeer(this);

    /// `null` means the amount is not known: the block steps along the bar.
    internal void Set(double? value, bool hasFailed = false)
    {
        fraction = value;
        failed = hasFailed;
        stepping = value == null && !hasFailed;
        if (value is double v) {
            int bucket = v >= 1 ? 100 : (int)Math.Floor(Math.Clamp(v,0,1) * 10) * 10;
            if (bucket != SpokenValue) {
                int was = SpokenValue;
                SpokenValue = bucket;
                (FrameworkElementAutomationPeer.FromElement(this) as BarPeer)?.Changed(was,bucket);
            }
        }
        if (stepping && !ReduceMotion) { if (!timer.IsEnabled) timer.Start(); } else timer.Stop();
        if (!stepping) offset = 0;
        fill.Background = Paint(failed ? Red : Ink);
        Layout();
    }

    private void Step()
    {
        double width = Math.Max(1,clip.ActualWidth);
        offset += 8;
        if (offset >= width) offset = -width * 0.2;
        Layout();
    }

    private void Layout()
    {
        double inner = Math.Max(0,clip.ActualWidth);
        fill.Width = stepping ? 0 : inner * Math.Clamp(fraction ?? 0,0,1);
        block.Visibility = stepping ? Visibility.Visible : Visibility.Collapsed;
        block.Width = inner * 0.2;
        block.Margin = new(ReduceMotion ? 0 : offset,0,0,0);
    }
}

internal sealed class BarPeer(HardBar owner) : FrameworkElementAutomationPeer(owner), IRangeValueProvider
{
    protected override AutomationControlType GetAutomationControlTypeCore() => AutomationControlType.ProgressBar;
    protected override string GetClassNameCore() => "ProgressBar";
    protected override object GetPatternCore(PatternInterface pattern) =>
        pattern == PatternInterface.RangeValue ? this : base.GetPatternCore(pattern);

    public bool IsReadOnly => true;
    public double LargeChange => 10;
    public double Maximum => 100;
    public double Minimum => 0;
    public double SmallChange => 1;
    public double Value => owner.SpokenValue;
    public void SetValue(double value) { }

    internal void Changed(double was, double now) =>
        RaisePropertyChangedEvent(RangeValuePatternIdentifiers.ValueProperty,was,now);
}

/// A closed disclosure (5.9): a triangle, the word Details, and a box of machine text. Space and Enter toggle it and
/// screen readers announce collapsed or expanded.
internal sealed class DetailsBox : StackPanel
{
    private readonly DetailsToggle toggle;
    private readonly TextBlock label;
    private readonly StackPanel box = Stack(8);
    private readonly TextBlock body;
    private readonly Func<string> text;
    private readonly Func<int> count;

    internal DetailsBox(Func<string> text, Func<int>? count = null, bool open = false)
    {
        this.text = text;
        this.count = count ?? (() => 0);
        Spacing = 8;
        label = SystemText("",15,Ink2,true);
        toggle = new DetailsToggle { Content = label, BorderThickness = new(0), Background = Clear, Padding = new(2,4,2,5),
            MinHeight = 28, HorizontalAlignment = HorizontalAlignment.Left, UseSystemFocusVisuals = false, CornerRadius = new(0) };
        foreach (var state in new[]{"","PointerOver","Pressed","Disabled"}) {
            toggle.Resources["ButtonBackground"+state] = Clear;
            toggle.Resources["ButtonBorderBrush"+state] = Clear;
        }
        body = MonoText("");
        var framed = new Border { BorderBrush = Paint(Line), BorderThickness = new(1), Padding = new(8), Child = body };
        AutomationProperties.SetName(body,"Details text");
        box.Children.Add(framed);
        box.Children.Add(Link(Texts.CopyDetails,() => Clipboard.Set(this.text())));
        Children.Add(Frame(toggle));
        toggle.Click += (_,_) => Open = !Open;
        Open = open;
        Refresh();
    }

    internal bool Open {
        get => toggle.Expanded;
        set {
            toggle.SetExpanded(value);
            if (value) { if (!Children.Contains(box)) Children.Add(box); Refresh(); }
            else Children.Remove(box);
            label.Text = (value ? "▾ " : "▸ ") + Title();
        }
    }

    private string Title() { int n = count(); return n > 0 ? $"Details ({n} {(n == 1 ? "note" : "notes")})" : "Details"; }

    internal void Refresh()
    {
        body.Text = text();
        label.Text = (Open ? "▾ " : "▸ ") + Title();
        AutomationProperties.SetName(toggle,Title());
        if (!Open) return;
    }
}

internal static class Clipboard
{
    internal static void Set(string text)
    {
        try {
            var package = new Windows.ApplicationModel.DataTransfer.DataPackage();
            package.SetText(text);
            Windows.ApplicationModel.DataTransfer.Clipboard.SetContent(package);
        } catch { /* Copying is a convenience. */ }
    }
}

internal sealed class DetailsToggle : Button
{
    internal bool Expanded { get; private set; }

    internal void SetExpanded(bool value)
    {
        if (Expanded == value) return;
        bool was = Expanded;
        Expanded = value;
        if (FrameworkElementAutomationPeer.FromElement(this) is DetailsPeer peer) peer.Changed(was,value);
    }

    protected override AutomationPeer OnCreateAutomationPeer() => new DetailsPeer(this);
}

internal sealed class DetailsPeer(DetailsToggle owner) : ButtonAutomationPeer(owner), IExpandCollapseProvider
{
    protected override object GetPatternCore(PatternInterface pattern) =>
        pattern == PatternInterface.ExpandCollapse ? this : base.GetPatternCore(pattern);

    public ExpandCollapseState ExpandCollapseState => owner.Expanded ? ExpandCollapseState.Expanded : ExpandCollapseState.Collapsed;
    public void Expand() => owner.SetExpanded(true);
    public void Collapse() => owner.SetExpanded(false);

    internal void Changed(bool was, bool now) =>
        RaisePropertyChangedEvent(ExpandCollapsePatternIdentifiers.ExpandCollapseStateProperty,
            was ? ExpandCollapseState.Expanded : ExpandCollapseState.Collapsed,
            now ? ExpandCollapseState.Expanded : ExpandCollapseState.Collapsed);
}

/// A drive as a full width radio button (5.11): the arrow keys move and select, the name says if it is selected.
internal sealed class DriveCard : RadioButton
{
    private readonly TextBlock status;
    private readonly Border face;
    private readonly bool enabledCard;
    private readonly bool eligibleStatic;
    private readonly string spokenBase;
    private bool hovering;

    internal DriveCard(UsbDrive disk, string reason, string statusWord, bool selectable, bool eligibleStatic = false)
    {
        enabledCard = selectable;
        this.eligibleStatic = eligibleStatic;
        Template = (ControlTemplate)XamlReader.Load(
            "<ControlTemplate xmlns='http://schemas.microsoft.com/winfx/2006/xaml/presentation' TargetType='RadioButton'>" +
            "<ContentPresenter HorizontalContentAlignment='Stretch' VerticalContentAlignment='Stretch'/></ControlTemplate>");
        HorizontalAlignment = HorizontalAlignment.Stretch;
        HorizontalContentAlignment = HorizontalAlignment.Stretch;
        Padding = new(0);
        UseSystemFocusVisuals = false;
        GroupName = "drives";
        IsEnabled = selectable;
        var grid = Columns(0,-1);
        grid.ColumnSpacing = 12;
        var summary = Stack(4);
        summary.Children.Add(Voice(disk.Name,24,selectable || eligibleStatic ? Ink : Muted));
        summary.Children.Add(SystemText(disk.Detail,15,Ink2));
        if (reason != "") summary.Children.Add(Voice(reason,18,Muted));
        grid.Put(summary);
        status = SystemText(statusWord,16,selectable || eligibleStatic ? Ink : Muted,true);
        status.VerticalAlignment = VerticalAlignment.Top;
        status.Margin = new(0,4,0,0);
        grid.Put(status,1);
        face = new Border { Padding = new(14,10,14,12), BorderThickness = new(2), Child = grid };
        Content = face;
        spokenBase = $"{disk.Name}, {Rules.GB(disk.Size)}, {disk.Location}, {disk.VolumeText}";
        PointerEntered += (_,_) => { hovering = true; Refresh(); };
        PointerExited += (_,_) => { hovering = false; Refresh(); };
        Checked += (_,_) => { status.Text = Texts.Selected; Refresh(); };
        Unchecked += (_,_) => { status.Text = Texts.Select; Refresh(); };
        AutomationProperties.SetName(this,spokenBase + ", " + (selectable ? "not selected" : eligibleStatic ? "eligible" : "unavailable, " + reason));
        Refresh();
    }

    internal void Refresh()
    {
        bool chosen = IsChecked == true;
        face.BorderBrush = Paint(chosen || eligibleStatic ? Ink : Line);
        face.Background = Paint(chosen || (hovering && enabledCard) ? Pale : Paper);
        if (enabledCard) AutomationProperties.SetName(this,spokenBase + ", " + (chosen ? "selected" : "not selected"));
    }
}

/// The dialog panel (5.13): paper, 2 px ink, the hard shadow. Buttons sit on the right, the safe one is the primary.
internal static class DialogCard
{
    internal static FrameworkElement Build(string title, FrameworkElement content, out Button? safe,
        params (string label, Action action, bool primary)[] buttons)
    {
        var inner = Stack(16);
        inner.Padding = new(24,20,24,20);
        var heading = SystemText(title,21,Ink,true);
        AutomationProperties.SetHeadingLevel(heading,AutomationHeadingLevel.Level1);
        inner.Children.Add(heading);
        inner.Children.Add(content);
        var row = Stack(12,true);
        row.HorizontalAlignment = HorizontalAlignment.Right;
        row.Margin = new(0,4,6,6);
        safe = null;
        foreach (var (label, action, primary) in buttons) {
            var b = Desk.Button(label,action,primary);
            row.Children.Add(Framed(b,primary));
            if (primary) safe = b;
        }
        inner.Children.Add(row);
        var layers = new Grid { Width = 524, MaxWidth = 524 };
        layers.Children.Add(new Border { Background = Paint(Ink), Margin = new(4,4,0,0) });
        layers.Children.Add(new Border { Background = Paint(Paper), BorderBrush = Paint(Ink), BorderThickness = new(2),
            Margin = new(0,0,4,4), Child = inner });
        return layers;
    }
}
