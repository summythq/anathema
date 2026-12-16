using Microsoft.UI;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Documents;
using Microsoft.UI.Xaml.Markup;
using Microsoft.UI.Xaml.Media;
using Windows.UI;
using Windows.UI.Text;
using Windows.UI.ViewManagement;
using static Microsoft.UI.Xaml.HorizontalAlignment;

namespace Anathema;

/// The design tokens (DESIGN.md section 2) and the small components built from them (section 5).
internal static class Desk
{
    internal const uint Ground = 0xD1D1D2, Ink = 0x111111, Ink2 = 0x3A3A3C, Muted = 0x55555A,
        Paper = 0xFFFFFF, Line = 0xBDBDBF, Red = 0xD7191F, RedDark = 0xAB1016, OnRed = 0xFFF6F3, Pale = 0xEFEFF0,
        Works = 0xC6F04E, WorksInk = 0x141A04, No = 0x4C070B, NoInk = 0xFFDAD6, DarkRed = 0x9A1012;

    /// Device pixels per DIP of the window's monitor. Art and hairlines follow it (section 4).
    internal static double Scale { get; private set; } = 1;
    internal static event Action? ScaleChanged;
    internal static void SetScale(double scale)
    {
        scale = Math.Clamp(scale, 1, 5);
        if (Math.Abs(scale - Scale) < 0.001) return;
        Scale = scale;
        ScaleChanged?.Invoke();
    }

    /// Whole device pixels for a size in DIPs, so rules and cells never blur at 125 or 150 percent.
    internal static double Px(double dips) => Math.Max(1, Math.Round(dips * Scale)) / Scale;

    /// The OS text size setting (Settings, Accessibility, Text size). 1 to 2.25.
    internal static double TextScale { get; private set; } = 1;
    internal static bool HighContrast { get; private set; }
    internal static bool ReduceMotion { get; private set; }
    internal static void ReadSettings()
    {
        try { TextScale = Math.Clamp(new UISettings().TextScaleFactor, 1, 2.25); } catch { TextScale = 1; }
        try { HighContrast = new AccessibilitySettings().HighContrast; } catch { HighContrast = false; }
        try { ReduceMotion = !new UISettings().AnimationsEnabled; } catch { ReduceMotion = false; }
    }

    internal static Color Color(uint rgb) => ColorHelper.FromArgb(255,(byte)(rgb>>16),(byte)(rgb>>8),(byte)rgb);

    private static Color System(string key, uint fallback) =>
        Application.Current.Resources.TryGetValue(key, out var v) && v is Color c ? c : Color(fallback);

    /// In a high contrast theme every token becomes a system colour and the 2 px borders stay (section 9.1).
    private static Color Mapped(uint rgb) => rgb switch {
        Ground or Paper or Pale or Works or No => System("SystemColorWindowColor", 0xFFFFFF),
        Ink or Ink2 or Muted or Line or WorksInk or NoInk or DarkRed => System("SystemColorWindowTextColor", 0x000000),
        Red or RedDark => System("SystemColorHighlightColor", 0x000000),
        OnRed => System("SystemColorHighlightTextColor", 0xFFFFFF),
        _ => Color(rgb)
    };

    internal static Color Tone(uint rgb) => HighContrast ? Mapped(rgb) : Color(rgb);
    internal static SolidColorBrush Paint(uint rgb) => new(Tone(rgb));
    internal static SolidColorBrush Clear => new(Colors.Transparent);
    /// Disabled text: `muted`, or the system GrayText in high contrast.
    internal static SolidColorBrush DisabledText => HighContrast ? new(System("SystemColorGrayTextColor", 0x808080)) : Paint(Muted);

    // Faces. Non-Latin text falls back through the Windows chain (section 9.1), never to a synthesised bold.
    private const string Fallback = ", Segoe UI Variable, Segoe UI, Yu Gothic UI, Microsoft YaHei UI, Malgun Gothic, Nirmala UI, Leelawadee UI";
    internal static readonly FontFamily Pixel = new("ms-appx:///Assets/Fonts/PixelifySans.ttf#Pixelify Sans" + Fallback);
    internal static readonly FontFamily PixelBold = new("ms-appx:///Assets/Fonts/PixelifySans-600.ttf#Pixelify Sans" + Fallback);
    internal static readonly FontFamily Garamond = new("ms-appx:///Assets/Fonts/EBGaramondCond.ttf#EB Garamond Cond" + Fallback);
    internal static readonly FontFamily Mono = new("ms-appx:///Assets/Fonts/MartianMono.ttf#Martian Mono SemiExpanded" + Fallback);

    internal static TextBlock SystemText(string text, double size = 16, uint color = Ink, bool bold = false)
    {
        var label = new TextBlock { Text = text, FontFamily = bold ? PixelBold : Pixel,
            FontSize = size, Foreground = Paint(color), TextWrapping = TextWrapping.Wrap,
            FontWeight = new FontWeight { Weight = (ushort)(bold ? 600 : 400) } };
        Typography.SetStandardLigatures(label,false);
        return label;
    }

    /// Our voice. Line height is round(size x 1.17), or 1.4 when the text needs a non-Latin fallback font (9.7).
    internal static TextBlock Voice(string text, double size = 22, uint color = Ink)
    {
        double ratio = NeedsTallLines(text) ? 1.4 : 1.17;
        return new() {
            Text = text, FontFamily = Garamond, FontSize = size, Foreground = Paint(color),
            TextWrapping = TextWrapping.Wrap, LineHeight = Math.Round(size * ratio * TextScale),
            LineStackingStrategy = LineStackingStrategy.BlockLineHeight
        };
    }

    private static bool NeedsTallLines(string text) => text.Any(c => c > 0x03FF && !char.IsSurrogate(c) && c is not ('…' or '’' or '‘' or '“' or '”' or '×' or '–' or '—' or '•'));

    internal static TextBlock MonoText(string text, uint color = Ink) => new() {
        Text = text, FontFamily = Mono, FontSize = 12, Foreground = Paint(color), TextWrapping = TextWrapping.Wrap,
        IsTextSelectionEnabled = true
    };

    internal static Grid Columns(params double[] widths)
    {
        var grid = new Grid();
        foreach (var w in widths) grid.ColumnDefinitions.Add(new ColumnDefinition {
            Width = w < 0 ? GridLength.Auto : w == 0 ? new GridLength(1,GridUnitType.Star) : new GridLength(w)
        });
        return grid;
    }

    internal static Grid Rows(params double[] heights)
    {
        var grid = new Grid();
        foreach (var h in heights) grid.RowDefinitions.Add(new RowDefinition {
            Height = h < 0 ? GridLength.Auto : h == 0 ? new GridLength(1,GridUnitType.Star) : new GridLength(h)
        });
        return grid;
    }

    internal static void Put(this Grid parent, FrameworkElement child, int col = 0, int row = 0)
    {
        Grid.SetColumn(child,col);
        Grid.SetRow(child,row);
        parent.Children.Add(child);
    }

    internal static StackPanel Stack(double gap = 12, bool horizontal = false) => new() {
        Spacing = gap, Orientation = horizontal ? Orientation.Horizontal : Orientation.Vertical
    };

    /// A rule: one device pixel, whatever the display scale (section 2.4).
    internal static Border Rule(uint color = Line)
    {
        var rule = new Border { Background = Paint(color), Height = 1 / Scale };
        void Fit() => rule.Height = 1 / Scale;
        rule.Loaded += (_,_) => { Fit(); ScaleChanged += Fit; };
        rule.Unloaded += (_,_) => ScaleChanged -= Fit;
        return rule;
    }

    // Focus: a 2 px red ring, 3 px outside the control and outside its own ring, same corner shape, keyboard only (2.5).
    /// Wraps `control` in a grid that draws the focus ring around it. Alignment and margin move to the wrapper.
    internal static FrameworkElement Frame(FrameworkElement control, double radius = 0, double gap = 3)
    {
        var wrap = new Grid { HorizontalAlignment = control.HorizontalAlignment, VerticalAlignment = control.VerticalAlignment,
            Margin = control.Margin };
        control.Margin = new(0);
        control.HorizontalAlignment = HorizontalAlignment.Stretch;
        control.VerticalAlignment = VerticalAlignment.Stretch;
        wrap.Children.Add(control);
        var ring = new Border { BorderThickness = new(2), BorderBrush = Clear, CornerRadius = new(radius),
            Margin = new(-(gap + 2)), IsHitTestVisible = false };
        AutomationProperties.SetAccessibilityView(ring,Microsoft.UI.Xaml.Automation.Peers.AccessibilityView.Raw);
        wrap.Children.Add(ring);
        control.GotFocus += (_,e) => {
            if (e.OriginalSource is Control c && c.FocusState == FocusState.Keyboard) ring.BorderBrush = Paint(Red);
        };
        control.LostFocus += (_,_) => ring.BorderBrush = Clear;
        return wrap;
    }

    internal static Button Button(string text, Action click, bool primary = false, bool danger = false)
    {
        var b = new Button {
            Content = text, FontFamily = PixelBold, FontSize = 17, FontWeight = new FontWeight {Weight=600},
            Background = Paint(danger ? Red : Paper), Foreground = Paint(danger ? OnRed : Ink),
            CornerRadius = new(10), BorderThickness = new(2), BorderBrush = Paint(Ink),
            Padding = new(16,6,16,8), MinHeight = 38, MinWidth = primary ? 104 : 78,
            VerticalAlignment = VerticalAlignment.Center, UseSystemFocusVisuals = false,
            HorizontalAlignment = HorizontalAlignment.Left
        };
        Typography.SetStandardLigatures(b,false);
        var hover = HighContrast ? Red : danger ? RedDark : Pale;
        b.Resources["ButtonBackgroundPointerOver"] = Paint(hover);
        b.Resources["ButtonBorderBrushPointerOver"] = Paint(Ink);
        b.Resources["ButtonForegroundPointerOver"] = Paint(HighContrast ? OnRed : danger ? OnRed : Ink);
        b.Resources["ButtonBackgroundPressed"] = Paint(Ink);
        b.Resources["ButtonForegroundPressed"] = Paint(Paper);
        b.Resources["ButtonBorderBrushPressed"] = Paint(Ink);
        b.Resources["ButtonBorderBrushDisabled"] = Paint(Line);
        b.Resources["ButtonForegroundDisabled"] = DisabledText;
        b.Resources["ButtonBackgroundDisabled"] = Paint(Pale);
        b.Click += (_,_) => click();
        return b;
    }

    /// The ring of a primary or danger button: a 2 px paper gap, then a 3 px ink border at radius 15 (5.1).
    internal static Border Ring(Button button)
    {
        var ring = new Border { BorderThickness = new(3), BorderBrush = Paint(Ink), CornerRadius = new(15),
            Padding = new(2), Child = button, Background = Paint(Paper), VerticalAlignment = VerticalAlignment.Center };
        button.IsEnabledChanged += (_,_) => ring.BorderBrush = Paint(button.IsEnabled ? Ink : Line);
        return ring;
    }

    /// A button as it goes into a footer or a row, with its ring and its focus ring.
    internal static FrameworkElement Framed(Button button, bool ring)
    {
        if (!ring) return Frame(button,10);
        var withRing = Ring(button);
        return Frame(withRing,15,3);
    }

    internal static Button Link(string text, Action click, uint color = Ink2)
    {
        var label = SystemText(text,15,color);
        label.TextDecorations = TextDecorations.Underline;
        var b = new Button {
            Content = label, BorderThickness = new(0), Background = Clear,
            Padding = new(2,4,2,5), MinHeight = 28, HorizontalAlignment = Left,
            VerticalAlignment = VerticalAlignment.Center, CornerRadius = new(0), UseSystemFocusVisuals = false
        };
        foreach (var state in new[]{"","PointerOver","Pressed","Disabled"}) {
            b.Resources["ButtonBackground"+state] = Clear;
            b.Resources["ButtonBorderBrush"+state] = Clear;
        }
        b.PointerEntered += (_,_) => label.Foreground = Paint(Ink);
        b.PointerExited += (_,_) => label.Foreground = Paint(color);
        b.PointerPressed += (_,_) => label.Foreground = Paint(Red);
        b.PointerReleased += (_,_) => label.Foreground = Paint(Ink);
        b.PointerCaptureLost += (_,_) => label.Foreground = Paint(color);
        b.IsEnabledChanged += (_,_) => label.Foreground = b.IsEnabled ? Paint(color) : DisabledText;
        AutomationProperties.SetName(b,text);
        b.Click += (_,_) => click();
        return b;
    }

    internal static FrameworkElement Title(string caption)
    {
        var g = new Grid { Height = 35, Background = Paint(Paper) };
        var stripes = Stack(Px(3));
        stripes.Margin = new(6,0,6,0);
        stripes.VerticalAlignment = VerticalAlignment.Center;
        for (var i = 0; i < 6; ++i) stripes.Children.Add(new Border { Background = Paint(Ink), Height = Px(1) });
        g.Put(stripes);
        var plate = new Border { Background = Paint(Paper), Padding = new(13,0,13,1), HorizontalAlignment = Center,
            VerticalAlignment = VerticalAlignment.Center, Child = SystemText(caption,18,Ink,true) };
        // The caption repeats the sidebar, so assistive technology skips it (section 8).
        AutomationProperties.SetAccessibilityView(g,Microsoft.UI.Xaml.Automation.Peers.AccessibilityView.Raw);
        g.Put(plate);
        return new Border { BorderBrush = Paint(Ink), BorderThickness = new(0,0,0,2), Child = g };
    }

    internal static FrameworkElement WindowPanel(UIElement content)
    {
        var layers = new Grid();
        layers.Children.Add(new Border { Background=Paint(Ink), Margin=new(4,4,0,0) });
        layers.Children.Add(new Border { Background=Paint(Paper), BorderBrush=Paint(Ink), BorderThickness=new(2),
            Margin=new(0,0,4,4),Child=content });
        return layers;
    }

    /// A warning or note: a 4 px bar, 12 of space, then the text (5.3).
    internal static FrameworkElement Notice(string message, bool warning = true) => Notice(Voice(message,20,Ink2),warning);

    internal static FrameworkElement Notice(FrameworkElement content, bool warning = true)
    {
        content.Margin = new(12,0,0,1);
        return new Border { BorderThickness = new(4,0,0,0), BorderBrush = Paint(warning ? Red : Ink), Child = content };
    }

    /// The 22 px square tick (5.4). The whole row is the control, so the ring and the click cover the label too.
    internal static CheckBox Tick(string text, out FrameworkElement framed)
    {
        var cb = new CheckBox { Content = null, HorizontalAlignment = HorizontalAlignment.Stretch,
            MinHeight = 28, Padding = new(0), UseSystemFocusVisuals = false, MinWidth = 0, IsTabStop = true };
        cb.Template = (ControlTemplate)XamlReader.Load(
            "<ControlTemplate xmlns='http://schemas.microsoft.com/winfx/2006/xaml/presentation' TargetType='CheckBox'>" +
            "<ContentPresenter HorizontalContentAlignment='Stretch' VerticalContentAlignment='Center'/></ControlTemplate>");
        var box = new Border { Width = 22, Height = 22, BorderThickness = new(2), BorderBrush = Paint(Ink),
            Background = Paint(Paper), VerticalAlignment = VerticalAlignment.Top, Margin = new(0,1,0,0) };
        var mark = new Microsoft.UI.Xaml.Shapes.Polyline { Stroke = Paint(Ink), StrokeThickness = 3,
            Points = new PointCollection { new(4,10), new(8,14), new(15,5) }, Visibility = Visibility.Collapsed,
            StrokeLineJoin = PenLineJoin.Miter, StrokeStartLineCap = PenLineCap.Square, StrokeEndLineCap = PenLineCap.Square };
        box.Child = new Canvas { Width = 18, Height = 18, Children = { mark } };
        var label = Voice(text,20);
        label.Margin = new(12,0,0,0);
        var row = Columns(-1,0);
        row.Put(box);
        row.Put(label,1);
        cb.Content = row;
        cb.Checked += (_,_) => mark.Visibility = Visibility.Visible;
        cb.Unchecked += (_,_) => mark.Visibility = Visibility.Collapsed;
        cb.PointerEntered += (_,_) => box.Background = Paint(Pale);
        cb.PointerExited += (_,_) => box.Background = Paint(Paper);
        AutomationProperties.SetName(cb,text);
        framed = Frame(cb);
        return cb;
    }

    /// Text boxes: 2 px ink border, radius 0, `paper`, `sys-body` 16 (5.5). The ring comes from `Frame`.
    internal static void StyleField(Control field, string name, string placeholder = "")
    {
        field.BorderThickness = new(2); field.BorderBrush = Paint(Ink); field.CornerRadius = new(0);
        field.Background = Paint(Paper); field.Foreground = Paint(Ink); field.FontFamily = Pixel; field.FontSize = 16;
        field.Padding = new(10,8,10,8); field.MinHeight = 38; field.UseSystemFocusVisuals = false;
        foreach (var s in new[]{"","PointerOver","Focused"}) {
            field.Resources["TextControlBackground"+s] = Paint(Paper);
            field.Resources["TextControlBorderBrush"+s] = Paint(Ink);
            field.Resources["TextControlForeground"+s] = Paint(Ink);
            field.Resources["TextControlPlaceholderForeground"+s] = Paint(Muted);
            field.Resources["TextControlElevationBorderBrush"+(s == "" ? "" : s)] = Paint(Ink);
        }
        field.Resources["TextControlElevationBorderFocusedBrush"] = Paint(Ink);
        field.Resources["TextControlBorderThemeThickness"] = new Thickness(2);
        field.Resources["TextControlBorderThemeThicknessFocused"] = new Thickness(2);
        field.Resources["TextControlSelectionHighlightColor"] = Color(Ink);
        AutomationProperties.SetName(field,name);
        if (field is TextBox t) t.PlaceholderText = placeholder;
        if (field is PasswordBox p) p.PlaceholderText = placeholder;
    }

    /// A label above a field (5.5).
    internal static StackPanel Labelled(string label, FrameworkElement field)
    {
        var s = Stack(4);
        s.Children.Add(SystemText(label,15,Muted));
        s.Children.Add(Frame(field));
        return s;
    }

    /// The verdict chip (5.6): the word is always shown, colour only helps.
    internal static FrameworkElement Chip(string verdict, string status)
    {
        (uint bg, uint fg) = status switch {
            "supported" => (Works, WorksInk), "unsupported" => (No, NoInk), "partial" => (Ink, Paper), _ => (Pale, Ink2)
        };
        var chip = new Border { Background = Paint(bg), Padding = new(9,4,9,4), VerticalAlignment = VerticalAlignment.Top,
            HorizontalAlignment = HorizontalAlignment.Right, Child = SystemText(verdict,15,fg,true) };
        if (HighContrast) { chip.BorderBrush = Paint(Ink); chip.BorderThickness = new(1); }
        AutomationProperties.SetAccessibilityView(chip,Microsoft.UI.Xaml.Automation.Peers.AccessibilityView.Raw);
        return chip;
    }
}
