using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using static Anathema.Desk;

namespace Anathema;

/// The notices that ship with the program, embedded from the repository at build time (Anathema.csproj).
/// The third-party part is the same text `anathema-core licenses` prints.
internal static class Licenses
{
    internal static string Text() =>
        "Anathema\n\n" + Read("anathema") +
        "\nThird-party code\n\n" + Read("third-party").Replace("# Third-party code\n","").TrimStart() +
        "\n## ACPICA licence (AnathemaACPIPlatform.kext)\n\n" + Read("acpica") +
        "\nFonts\n\n" + Read("eb-garamond") + "\n" + Read("martian-mono") + "\n" + Read("pixelify-sans");

    private static string Read(string name)
    {
        using var stream = typeof(Licenses).Assembly.GetManifestResourceStream("licenses." + name)
            ?? throw new InvalidOperationException("Missing license text: " + name);
        using var reader = new StreamReader(stream);
        var text = reader.ReadToEnd().Replace("\r\n", "\n").Trim();
        return text.Length > 0 ? text + "\n" : throw new InvalidOperationException("Empty license text: " + name);
    }
}

internal sealed partial class InstallerWindow
{
    private async Task ShowLicenses()
    {
        var text = MonoText(Licenses.Text());
        text.IsTextSelectionEnabled = true;
        var view = new ScrollViewer { Content = text, Height = 360, Padding = new(0,0,14,0), IsTabStop = true,
            HorizontalScrollBarVisibility = ScrollBarVisibility.Disabled };
        AutomationProperties.SetName(view,Texts.LicensesTitle);
        var content = Stack(10);
        content.Children.Add(SystemText(Texts.LicensesBody,16,Ink2));
        content.Children.Add(view);
        await Dialog(Texts.LicensesTitle,content,(Texts.Close,true));
    }
}
