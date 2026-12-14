using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using static Anathema.Desk;

namespace Anathema;

internal sealed partial class InstallerWindow
{
    private void ShowPicker(bool inspect)
    {
        if (!inspect && built is not {Valid:true}) return;
        Page(inspect ? Step.Welcome : Step.Pick);
        if (inspect) {
            headline.Text="Your USB drives.";
            title.Children.Clear();
            title.Put(Desk.Title("USB drives"));
        }
        selected=null;
        Loading("Looking for removable USB drives…");
        links.Children.Add(Link("Rescan",()=>ShowPicker(inspect)));
        if (inspect) ActionButton("Back to steps",ShowWelcome,true);
        else ActionButton("Back",ShowAccount);
        var next=inspect ? null : ActionButton("Next",ShowConfirm,true);
        if (next!=null) next.IsEnabled=false;
        _=Busy(async token=>{
            var phase=await bridge.Run("disks",token);
            token.ThrowIfCancellationRequested();
            body.Children.Clear();
            body.Children.Add(Voice(inspect ? "This is a read-only list. You’ll choose the destination after the installer image is ready." :
                $"Select a USB drive for the {Rules.GB(built!.Size)} image. Nothing is erased until you confirm.",22));
            if (phase.Disks.Count==0) {
                body.Children.Add(Notice("No USB drives found. Connect a removable drive of 32 GB or more, then choose Rescan.",false));
                return;
            }
            var choices=new List<(Button button,UsbDrive disk,TextBlock verdict)>();
            foreach (var disk in phase.Disks.OrderBy(d=>d.Number)) {
                var problem=disk.Problem(inspect ? 0 : built!.Size);
                var grid=Columns(0,-1);
                grid.ColumnSpacing=12;
                var summary=Stack(4);
                summary.Children.Add(Voice(disk.Name,24));
                summary.Children.Add(SystemText(disk.Location,15,Ink2));
                if (problem!="") summary.Children.Add(Voice(problem,19,Muted));
                grid.Put(summary);
                var status=SystemText(problem!="" ? "Unavailable" : inspect ? "Eligible" : "Select",16,problem==""?Ink:Muted,true);
                status.VerticalAlignment=VerticalAlignment.Center;
                grid.Put(status,1);
                if (inspect || problem!="") {
                    body.Children.Add(new Border{Padding=new(14,10,14,12),BorderThickness=new(2),
                        BorderBrush=Paint(problem=="" ? Ink : Line),Child=grid});
                } else {
                    var card=Desk.Button("",()=> {
                        selected=disk;
                        foreach (var (button,d,v) in choices) {
                            bool chosen=d==disk;
                            button.BorderBrush=Paint(chosen?Ink:Line);
                            button.Background=Paint(chosen?Pale:Paper);
                            v.Text=chosen?"Selected":"Select";
                        }
                        next!.IsEnabled=true;
                    });
                    card.HorizontalAlignment=HorizontalAlignment.Stretch;
                    card.HorizontalContentAlignment=HorizontalAlignment.Stretch;
                    card.Content=grid;
                    card.CornerRadius=new(0);
                    card.BorderBrush=Paint(Line);
                    card.Padding=new(14,10,14,12);
                    AutomationProperties.SetName(card,"Select "+disk.Name+", "+disk.Location);
                    choices.Add((card,disk,status));
                    body.Children.Add(card);
                }
            }
            body.Children.Add(Voice("System disks and internal drives are hidden. Rescan after connecting or removing a drive.",19,Muted));
        },e=>Retry(e,()=>ShowPicker(inspect)));
    }

    private void ShowConfirm()
    {
        if (selected==null || built==null || selected.Problem(built.Size)!="") return;
        Page(Step.Confirm);
        var disk=selected;
        var image=built;
        body.Children.Add(Notice("Warning. This erases the selected disk completely. Everything on it will be lost."));
        body.Children.Add(Voice(disk.Name,29));
        body.Children.Add(SystemText(disk.Location,17,Ink,true));
        body.Children.Add(Rule());
        var backup=Tick("Writing erases the disk I choose. All files, other systems and partitions will be permanently lost. I have a backup.");
        body.Children.Add(backup);
        var typed=new TextBox { PlaceholderText="Exact drive name", MaxLength=256, BorderThickness=new(2),
            BorderBrush=Paint(Ink),CornerRadius=new(0),FontSize=18,IsSpellCheckEnabled=false,IsTextPredictionEnabled=false };
        string prompt=$"Type {disk.Name} to confirm you want to erase this {Rules.GB(disk.Size)} drive.";
        AutomationProperties.SetName(typed,prompt);
        body.Children.Add(Voice(prompt,21));
        body.Children.Add(typed);
        body.Children.Add(Voice("Windows may ask for administrator access. You cannot cancel once writing starts.",19,Muted));
        ActionButton("Back",()=>ShowPicker(false));
        var erase=ActionButton("Erase and write",()=>{
            if (Rules.CanConfirm(disk,image,backup.IsChecked==true,typed.Text))
                _=ShowWrite(disk,image,backup.IsChecked==true,typed.Text);
        },danger:true);
        erase.IsEnabled=false;
        void Validate()=>erase.IsEnabled=Rules.CanConfirm(disk,image,backup.IsChecked==true,typed.Text);
        typed.TextChanged+=(_,_)=>Validate();
        backup.Checked+=(_,_)=>Validate();
        backup.Unchecked+=(_,_)=>Validate();
    }

    private async Task ShowWrite(UsbDrive drive,BuiltImage image,bool backup,string typed)
    {
        if (writing || !Rules.CanConfirm(drive,image,backup,typed)) return;
        writing=true;
        Page(Step.Write);
        var progress=new Activity();
        body.Children.Add(SystemText(drive.Name+"   /   "+drive.Location,17,Ink,true));
        body.Children.Add(progress.Panel);
        body.Children.Add(Notice("Keep the USB drive connected and the PC awake until verification finishes."));
        try {
            await bridge.Write(drive,image,backup,typed,progress.OnEvent);
            progress.Finish("USB drive verified.");
            ShowDone(drive,image);
        }
        catch (Exception e) {
            body.Children.Clear();
            body.Children.Add(Voice("The USB drive isn’t ready.",30));
            body.Children.Add(Notice(e.Message));
            body.Children.Add(Voice("If writing started, the drive may be incomplete. Reconnect it, rescan and confirm again before retrying.",21));
            ActionButton("Rescan USB drives",()=>ShowPicker(false),true);
        }
        finally {writing=false;}
    }

    private void ShowDone(UsbDrive drive,BuiltImage image)
    {
        Page(Step.Done);
        body.Children.Add(Voice($"{drive.Name} passed readback verification.",25));
        body.Children.Add(Voice("Use the firmware boot menu to choose the USB drive. Your installed login is “"+user+"”.",21,Ink2));
        body.Children.Add(Rule());
        for(int i=0;i<image.Instructions.Length;i++) {
            var row=Columns(32,0);
            row.Put(SystemText((i+1).ToString("00"),16,Muted,true));
            row.Put(Voice(image.Instructions[i],20),1);
            body.Children.Add(row);
        }
        body.Children.Add(Notice("This confirms the data on the drive. Booting and installing on your hardware are still untested.",false));
        links.Children.Add(Link("Installation guide",()=>Open(Repository+"/blob/main/docs/install.md")));
        ActionButton("Finish",Close,true);
    }
}
