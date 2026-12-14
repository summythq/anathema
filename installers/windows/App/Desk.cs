using Microsoft.UI;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Documents;
using Microsoft.UI.Xaml.Media;
using Microsoft.UI.Xaml.Media.Imaging;
using Microsoft.UI.Xaml.Shapes;
using Windows.UI;
using Windows.UI.Text;
using static Microsoft.UI.Xaml.HorizontalAlignment;

namespace Anathema;

internal static class Desk
{
    internal const uint Ground = 0xD1D1D2, Ink = 0x111111, Ink2 = 0x3A3A3C, Muted = 0x55555A,
        Paper = 0xFFFFFF, Line = 0xBDBDBF, Red = 0xD7191F, Pale = 0xEFEFF0, Dark = 0x020202;
    internal static Color Color(uint rgb) => ColorHelper.FromArgb(255,(byte)(rgb>>16),(byte)(rgb>>8),(byte)rgb);
    internal static SolidColorBrush Paint(uint rgb) => new(Color(rgb));
    internal static readonly FontFamily Pixel = new("ms-appx:///Assets/Fonts/PixelifySans.ttf#Pixelify Sans");
    internal static readonly FontFamily PixelBold = new("ms-appx:///Assets/Fonts/PixelifySans-600.ttf#Pixelify Sans");
    internal static readonly FontFamily Garamond = new("ms-appx:///Assets/Fonts/EBGaramondCond.ttf#EB Garamond Cond");
    internal static readonly FontFamily Mono = new("ms-appx:///Assets/Fonts/MartianMono.ttf#Martian Mono SemiExpanded");

    internal static TextBlock SystemText(string text, double size = 16, uint color = Ink, bool bold = false)
    {
        var label = new TextBlock { Text = text, FontFamily = bold ? PixelBold : Pixel,
            FontSize = size, Foreground = Paint(color), TextWrapping = TextWrapping.Wrap,
            FontWeight = new FontWeight { Weight = (ushort)(bold ? 600 : 400) } };
        Typography.SetStandardLigatures(label,false);
        return label;
    }

    internal static TextBlock Voice(string text, double size = 22, uint color = Ink) => new() {
        Text = text, FontFamily = Garamond, FontSize = size, Foreground = Paint(color),
        TextWrapping = TextWrapping.Wrap, LineHeight = Math.Round(size * 1.17),
        LineStackingStrategy = LineStackingStrategy.BlockLineHeight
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

    internal static StackPanel Stack(double gap = 10, bool horizontal = false) => new() {
        Spacing = gap, Orientation = horizontal ? Orientation.Horizontal : Orientation.Vertical
    };

    internal static Border Rule(uint color = Line) => new() { Height = 1, Background = Paint(color) };

    internal static Button Button(string text, Action click, bool primary = false, bool danger = false)
    {
        var b = new Button {
            Content = text, FontFamily = PixelBold, FontSize = 17, FontWeight = new FontWeight {Weight=600},
            Background = Paint(danger ? Red : Paper), Foreground = Paint(danger ? 0xFFF6F3u : Ink),
            CornerRadius = new(10), BorderThickness = new(2), BorderBrush = Paint(Ink),
            Padding = new(17,6,17,7), MinHeight = 38, MinWidth = primary ? 104 : 78,
            VerticalAlignment = VerticalAlignment.Center, UseSystemFocusVisuals = true
        };
        Typography.SetStandardLigatures(b,false);
        b.Resources["ButtonBackgroundPointerOver"] = Paint(danger ? 0xAB1016u : Pale);
        b.Resources["ButtonBorderBrushPointerOver"] = Paint(Ink);
        b.Resources["ButtonForegroundPointerOver"] = Paint(danger ? Paper : Ink);
        b.Resources["ButtonBackgroundPressed"] = Paint(Ink);
        b.Resources["ButtonForegroundPressed"] = Paint(Paper);
        b.Resources["ButtonBorderBrushPressed"] = Paint(Ink);
        b.Resources["ButtonBorderBrushDisabled"] = Paint(Line);
        b.Resources["ButtonForegroundDisabled"] = Paint(Muted);
        b.Resources["ButtonBackgroundDisabled"] = Paint(Pale);
        b.Click += (_,_) => click();
        return b;
    }

    internal static Border Ring(Button button)
    {
        var ring = new Border { BorderThickness = new(3), BorderBrush = Paint(Ink), CornerRadius = new(15),
            Padding = new(2), Child = button, Background = Paint(Paper), VerticalAlignment = VerticalAlignment.Center };
        button.IsEnabledChanged += (_,_) => ring.BorderBrush = Paint(button.IsEnabled ? Ink : Line);
        return ring;
    }

    internal static Button Link(string text, Action click, uint color = Ink2)
    {
        var label = SystemText(text,15,color);
        label.TextDecorations = TextDecorations.Underline;
        var b = new Button {
            Content = label, BorderThickness = new(0), Background = new SolidColorBrush(Colors.Transparent),
            Padding = new(2,4,2,5), MinHeight = 28, HorizontalAlignment = Left,
            VerticalAlignment = VerticalAlignment.Center, CornerRadius = new(0)
        };
        AutomationProperties.SetName(b,text);
        b.Click += (_,_) => click();
        return b;
    }

    internal static FrameworkElement Title(string caption)
    {
        var g = new Grid { Height = 35, Background = Paint(Paper) };
        var stripes = Stack(3);
        stripes.Margin = new(6,0,6,0);
        stripes.VerticalAlignment = VerticalAlignment.Center;
        for (var i = 0; i < 6; ++i) stripes.Children.Add(Rule(Ink));
        g.Put(stripes);
        g.Put(new Border { Background = Paint(Paper), Padding = new(13,0,13,1), HorizontalAlignment = Center,
            VerticalAlignment = VerticalAlignment.Center, Child = SystemText(caption,18,Ink,true) });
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

    internal static FrameworkElement Mark(double size)
    {
        var grid = new Canvas { Width=13, Height=13 };
        for (var y=0;y<13;y++) for (var x=0;x<13;x++) {
            var dx=Math.Abs(6-x);
            var dy=Math.Abs(6-y);
            bool outer=dx<=5 && dy<=5 && (dy<=2 || dx<=4) && (dx<=2 || dy<=4);
            bool inner=dx<=3 && dy<=3 && (dy<=2 || dx<=2);
            bool slash=x+y is >=11 and <=13;
            if (!slash && (!outer || inner)) continue;
            var px=new Rectangle {Width=1,Height=1,Fill=Paint(slash?Red:Ink)};
            Canvas.SetLeft(px,x);
            Canvas.SetTop(px,y);
            grid.Children.Add(px);
        }
        return new Viewbox { Width=size,Height=size,Child=grid };
    }

    // One-bit artwork on the same grid as the wordmark, scaled at whole pixels.
    internal static FrameworkElement Computer()
    {
        var c = new Canvas { Width=64, Height=56 };
        void R(int x,int y,int w,int h,uint color=Ink) {
            var r = new Rectangle { Width=w,Height=h,Fill=Paint(color) };
            Canvas.SetLeft(r,x); Canvas.SetTop(r,y); c.Children.Add(r);
        }
        R(6,51,56,1); R(9,52,47,1,Line);
        R(4,38,53,12); R(5,39,50,9,Paper); R(55,39,1,10,Line);
        R(6,49,7,2); R(46,49,7,2);
        R(7,41,8,4); R(8,42,6,2,Paper); R(8,43,2,1);
        for (int i=0;i<5;i++) R(18+i*2,42,1,4);
        R(32,41,19,2); R(48,45,3,1,Red);
        R(19,34,21,4); R(20,34,18,3,Paper); R(35,34,3,3,Line);
        R(14,36,31,3); R(15,37,28,1,Paper);
        R(9,4,41,30); R(10,3,39,32); R(11,2,37,34);
        R(10,5,38,27,Paper); R(11,4,36,29,Paper); R(12,3,34,31,Paper);
        R(47,5,1,27,Line); R(11,33,35,1,Line);
        R(13,6,31,23); R(12,7,33,21); R(14,5,29,25);
        R(14,7,29,21,Paper); R(15,6,27,23,Paper);
        R(15,7,27,1,Line); R(14,8,1,19,Line);
        R(40,31,3,1); R(13,31,5,1);
        var logo=Mark(13); Canvas.SetLeft(logo,22); Canvas.SetTop(logo,11); c.Children.Add(logo);
        // The stick sits in front of the case.
        R(34,46,27,9); R(35,47,7,7,Paper); R(37,48,2,2); R(37,51,2,2);
        R(42,45,18,10); R(43,46,16,8,Red); R(58,46,1,8,0x9A1012);
        R(54,49,3,2,Paper);
        var picture=new Viewbox {Width=128,Height=112,Child=c,VerticalAlignment=VerticalAlignment.Center};
        AutomationProperties.SetName(picture,"A desktop computer and a red USB stick");
        return picture;
    }

    internal static FrameworkElement Notice(string message, bool warning = true)
    {
        var view = Voice(message,20,Ink2);
        view.Margin=new(12,0,0,1);
        return new Border { BorderThickness = new(4,0,0,0), BorderBrush=Paint(warning ? Red : Ink), Child=view };
    }

    internal static CheckBox Tick(string text)
    {
        var cb = new CheckBox { Content=Voice(text,20), HorizontalAlignment=HorizontalAlignment.Stretch,
            VerticalContentAlignment=VerticalAlignment.Center, Padding=new(7,4,0,4) };
        AutomationProperties.SetName(cb,text);
        return cb;
    }

    internal static Image Picture(string name, string label)
    {
        var image = new Image { Stretch = Microsoft.UI.Xaml.Media.Stretch.Uniform, Source = new BitmapImage(new Uri("ms-appx:///Assets/" + name)) };
        AutomationProperties.SetName(image,label);
        return image;
    }
}
