using Microsoft.UI;
using Microsoft.UI.Text;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Media;
using System.Text.Json.Nodes;
using Windows.UI;

namespace Anathema;

/// Brand look approximated for Windows: dark, one accent (#FF453A), clean.
static class Theme
{
    public static Color C(uint rgb) => Color.FromArgb(255, (byte)(rgb >> 16), (byte)(rgb >> 8), (byte)rgb);
    public static readonly Brush Bg = new SolidColorBrush(C(0x141414));
    public static readonly Brush Side = new SolidColorBrush(C(0x0E0E0E));
    public static readonly Brush Panel = new SolidColorBrush(C(0x1F1F21));
    public static readonly Brush Line = new SolidColorBrush(C(0x38383A));
    public static readonly Brush Text = new SolidColorBrush(C(0xF2F2F3));
    public static readonly Brush Dim = new SolidColorBrush(C(0xA1A1A6));
    public static readonly Brush Accent = new SolidColorBrush(C(0xFF453A));
    public static readonly Brush OnAccent = new SolidColorBrush(C(0xFFFFFF));
    public static readonly Brush Ok = new SolidColorBrush(C(0x32D74B));
    public static readonly Brush Warn = new SolidColorBrush(C(0xFFD60A));

    public static TextBlock Txt(string s, double size = 14, bool bold = false, Brush? color = null, bool wrap = true) => new()
    {
        Text = s, FontSize = size, FontWeight = bold ? FontWeights.SemiBold : FontWeights.Normal,
        Foreground = color ?? Text, TextWrapping = wrap ? TextWrapping.Wrap : TextWrapping.NoWrap,
    };

    public static Button Btn(string label, Action onClick, bool primary = false)
    {
        var b = new Button
        {
            Content = label, Padding = new Thickness(18, 7, 18, 7), CornerRadius = new CornerRadius(6), FontSize = 14,
        };
        if (primary) { b.Background = Accent; b.Foreground = OnAccent; }
        b.Click += (_, _) => onClick();
        return b;
    }

    public static Border Card(UIElement child, Brush? border = null) => new()
    {
        Background = Panel, BorderBrush = border ?? Line, BorderThickness = new Thickness(1),
        CornerRadius = new CornerRadius(8), Padding = new Thickness(14), Child = child,
    };

    public static StackPanel Stack(double spacing = 10) => new() { Spacing = spacing };
}

/// Steps, progress bar and a short log, fed with the bridge's events.
class ActivityView : StackPanel
{
    readonly TextBlock steps = Theme.Txt("", 14), bar = Theme.Txt("", 12, color: Theme.Dim), log = Theme.Txt("", 12, color: Theme.Dim), warn = Theme.Txt("", 13, color: Theme.Warn);
    readonly ProgressBar progress = new() { Minimum = 0, Maximum = 1, Foreground = Theme.Accent, IsIndeterminate = true };
    readonly List<string> done = new(), logs = new(), warnings = new();
    string? current;

    public ActivityView() { Spacing = 8; Children.Add(steps); Children.Add(progress); Children.Add(bar); Children.Add(warn); Children.Add(log); }

    public void Apply(JsonNode n)
    {
        switch ((string?)n["event"])
        {
            case "step":
                if (current != null) done.Add(current);
                current = (string?)n["title"] ?? (string?)n["id"];
                progress.IsIndeterminate = true; bar.Text = "";
                break;
            case "progress":
                long d = (long?)n["done"] ?? 0, t = (long?)n["total"] ?? 0;
                string unit = (string?)n["unit"] ?? "";
                if (t > 0)
                {
                    progress.IsIndeterminate = false; progress.Value = Math.Min(1, (double)d / t);
                    bar.Text = unit == "bytes" ? $"{Texts.Size(d)} of {Texts.Size(t)}" : $"{d} of {t} {unit}";
                }
                break;
            case "log":
                logs.Add((string?)n["text"] ?? ""); if (logs.Count > 6) logs.RemoveAt(0);
                break;
            case "warn":
                var w = (string?)n["text"] ?? ""; if (!warnings.Contains(w)) warnings.Add(w);
                break;
        }
        steps.Text = string.Join("\n", done.Select(s => "✓  " + s).Concat(current != null ? new[] { "●  " + current } : Array.Empty<string>()));
        log.Text = string.Join("\n", logs);
        warn.Text = string.Join("\n", warnings);
    }

    public void Finish() { if (current != null) { done.Add(current); current = null; } progress.IsIndeterminate = false; progress.Value = 1; steps.Text = string.Join("\n", done.Select(s => "✓  " + s)); }
    public void Stop() { progress.IsIndeterminate = false; progress.ShowError = true; }
}
