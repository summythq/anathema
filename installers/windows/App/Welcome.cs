using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using static Anathema.Desk;

namespace Anathema;

internal sealed partial class InstallerWindow
{
    /// A 7 px ink square and a line of text (6.1).
    private static FrameworkElement Bullet(string text, double size, uint color, double top)
    {
        var row = Columns(22,0);
        row.Put(new Border { Width = 7, Height = 7, Background = Paint(Ink), HorizontalAlignment = HorizontalAlignment.Left,
            VerticalAlignment = VerticalAlignment.Top, Margin = new(1,top,0,0) });
        row.Put(Voice(text,size,color),1);
        return row;
    }

    private void ShowWelcome()
    {
        Page(Step.Welcome);
        coreMissing = !bridge.Available;
        var intro=Columns(0,155);
        var lead=Stack(8);
        lead.VerticalAlignment=VerticalAlignment.Center;
        lead.Children.Add(Voice(Texts.WelcomeLead,34));
        lead.Children.Add(Voice(Texts.WelcomeBody,22,Ink2));
        intro.Put(lead);
        var art = PixelArt.Computer();
        art.HorizontalAlignment = HorizontalAlignment.Right;
        art.VerticalAlignment = VerticalAlignment.Center;
        intro.Put(art,1);
        body.Children.Add(intro);
        if (!coreMissing) AddCorePicker();
        body.Children.Add(Rule());
        body.Children.Add(SystemText(Texts.BeforeYouBegin,18,Ink,true));
        var needs=Stack(8);
        foreach (var item in Bridge.NativeBundle ? Texts.BeforeItemsNative : Texts.BeforeItems) needs.Children.Add(Bullet(item,20,Ink2,9));
        body.Children.Add(needs);
        body.Children.Add(Rule());
        if (coreMissing) {
            body.Children.Add(Notice(Texts.CoreMissing));
            var fix = Linked(Texts.OpenDownloadPage,()=>Open(Repository+"/releases"),out _);
            body.Children.Add(fix);
        } else {
            body.Children.Add(Notice(Texts.EarlyResearch));
        }
        var more=Stack(16,true);
        more.Children.Add(Linked(Texts.KnownLimitations,()=>_ = ShowLimits(),out _));
        more.Children.Add(Linked(Texts.ProjectFaq,()=>Open(Repository+"/blob/main/FAQ.md"),out _));
        more.Children.Add(Linked(Texts.LicensesTitle,()=>_ = ShowLicenses(),out _));
        body.Children.Add(more);
        FooterLink(Texts.UsbDrives,()=>ShowPicker(true));
        var begin = ActionButton(Texts.Begin,ShowCheck,Kind.Primary);
        begin.IsEnabled = !coreMissing;
        ShowBannerIfAny();
    }

    private async Task ShowLimits()
    {
        var panel=Stack(8);
        string[] notes = limitations.Length>0 ? limitations : Texts.LimitationsFallback;
        foreach (var item in notes) panel.Children.Add(Bullet(item,20,Ink,9));
        panel.Children.Add(Notice(Texts.LimitationsWarning));
        await Dialog(Texts.LimitationsTitle,panel,(Texts.Close,true));
    }
}
