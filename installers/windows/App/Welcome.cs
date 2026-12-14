using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Media;
using static Anathema.Desk;

namespace Anathema;

internal sealed partial class InstallerWindow
{
    private void ShowWelcome()
    {
        Page(Step.Welcome);
        var intro=Columns(0,155);
        var lead=Stack(8);
        lead.VerticalAlignment=VerticalAlignment.Center;
        lead.Children.Add(Voice("Make an installer USB.",34));
        lead.Children.Add(Voice("Anathema checks your PC, downloads macOS 27.3 from Apple and builds a USB drive you can start up from.",22,Ink2));
        intro.Put(lead);
        intro.Put(Computer(),1);
        body.Children.Add(intro);
        body.Children.Add(Rule());
        body.Children.Add(SystemText("Before you begin",18,Ink,true));
        var needs=Stack(9);
        void Need(string title,string copy) {
            var row=Columns(22,0);
            row.Put(new Border { Width=7,Height=7,Background=Paint(Ink),
                HorizontalAlignment=HorizontalAlignment.Left,VerticalAlignment=VerticalAlignment.Top,Margin=new(1,10,0,0) });
            row.Put(Voice(title + " " + copy,21,Ink2),1);
            needs.Children.Add(row);
        }
        Need("A 32 GB or larger USB drive.","Back it up first. Writing erases it.");
        Need("WSL 2 with Clang 17 or newer.","We’ll check this PC before the build.");
        Need("A fast connection and room to build.","The download is about 19 GB.");
        body.Children.Add(needs);
        body.Children.Add(Rule());
        body.Children.Add(Notice("Early research software. Graphics acceleration, Wi-Fi and sound are limited. Some PCs won’t boot."));
        var more=Stack(16,true);
        more.Children.Add(Link("Known limitations",()=>_ = ShowLimits()));
        more.Children.Add(Link("Project FAQ",()=>Open(Repository+"/blob/main/FAQ.md")));
        body.Children.Add(more);
        links.Children.Add(Link("Preview desktop",ShowPreview));
        links.Children.Add(Link("USB drives",()=>ShowPicker(true)));
        ActionButton("Begin",ShowCheck,true);
    }

    private async Task ShowLimits()
    {
        var panel=Stack(10);
        string[] notes = limitations.Length>0 ? limitations : [
            "The desktop uses software rendering.","Wi-Fi and sound may be unavailable.",
            "Most Ethernet adapters are untested.","Apple Account services are unavailable."
        ];
        foreach (var item in notes) panel.Children.Add(Voice("•  "+item,20));
        panel.Children.Add(Notice("Use a test account and keep personal data off this system. The loader is unsigned, and some macOS protections are incomplete."));
        await Dialog("Beta 1 limitations",panel);
    }

    private Grid? previewView;

    private void ShowPreview()
    {
        if (preview) return;
        preview=true;
        desk.Visibility=Visibility.Collapsed;
        root.Background=Paint(Dark);
        Caption(true);
        var view=Rows(0,-1,0,-1);
        view.Background=Paint(Dark);
        view.Padding=new(38,0,38,22);
        view.Put(Picture("banner.png","Anathema"));
        var begin=Desk.Button("Begin",()=>{ HidePreview(); ShowCheck(); },true,true);
        begin.HorizontalAlignment=HorizontalAlignment.Center;
        begin.Margin=new(0,3,0,24);
        begin.MinWidth=148;
        begin.FontSize=20;
        begin.BorderBrush=Paint(Red);
        view.Put(begin,0,1);
        var images=Columns(0,0);
        images.ColumnSpacing=22;
        for(var i=0;i<2;i++) {
            var cell=Rows(0,-1);
            var text = i==0 ? "Desktop" : "Lock screen";
            cell.Put(Picture(i==0 ? "desktop.png" : "lockscreen.webp",text));
            var label=SystemText(text,16,Paper);
            label.Margin=new(0,9,0,0);
            label.HorizontalAlignment=HorizontalAlignment.Center;
            cell.Put(label,0,1);
            images.Put(cell,i);
        }
        view.Put(images,0,2);
        var back=Link("Back to steps",HidePreview,Paper);
        back.Margin=new(0,10,0,0);
        view.Put(back,0,3);
        previewView=view;
        root.Put(view,0,1);
    }

    private void HidePreview()
    {
        if (previewView!=null) root.Children.Remove(previewView);
        previewView=null;
        preview=false;
        root.Background=Paint(Ground);
        Caption(false);
        desk.Visibility=Visibility.Visible;
    }
}
