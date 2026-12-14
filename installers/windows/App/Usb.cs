using Microsoft.UI.Dispatching;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using Windows.Devices.Enumeration;
using static Anathema.Desk;

namespace Anathema;

internal sealed partial class InstallerWindow
{
    // ---- 6 Choose a USB drive, and the read-only list on Welcome ----

    private Phase? lastDisks;
    private DeviceWatcher? watcher;

    private void StopWatching()
    {
        try { if (watcher != null && watcher.Status is DeviceWatcherStatus.Started or DeviceWatcherStatus.EnumerationCompleted) watcher.Stop(); }
        catch { /* already stopped */ }
        watcher = null;
    }

    private void ShowPicker(bool inspect)
    {
        if (!inspect && built is not {Valid:true}) return;
        StopWatching();
        Page(inspect ? Step.Welcome : Step.Pick);
        if (inspect) {
            SetHeadline(Texts.UsbDrivesHeadline);
            title.Children.Clear();
            title.Put(Desk.Title(Texts.UsbDrives));
        }
        selected=null;
        body.Children.Add(Voice(inspect ? Texts.UsbDrivesIntro : Texts.ChooseDriveLead(built!.Size),22,inspect ? Ink2 : Ink));
        var host=Stack(12);
        body.Children.Add(host);
        host.Children.Add(Loading(Texts.LookingForDrives));
        FooterLink(Texts.Rescan,()=>ShowPicker(inspect));
        Button? next=null;
        if (inspect) ActionButton(Texts.BackToSteps,ShowWelcome,Kind.Primary,back:true);
        else {
            ActionButton(Texts.Back,ShowAccount,back:true);
            next=ActionButton(Texts.Next,ShowConfirm,Kind.Primary);
            next.IsEnabled=false;
        }
        void Render() {
            if (lastDisks==null) return;
            RenderDrives(host,lastDisks,inspect,next);
        }
        async Task Load(bool first) {
            await Busy(async token=>{
                var phase=await bridge.Run("disks",token);
                token.ThrowIfCancellationRequested();
                lastDisks=phase;
                Render();
            },e=>{
                host.Children.Clear();
                host.Children.Add(ErrorPanel(Failures.From(e,"disk"),()=>ShowPicker(inspect)));
            });
        }
        _=Load(true);
        StartWatching(()=>{ if (current==(inspect?Step.Welcome:Step.Pick) && pending==null) _=Load(false); });
    }

    /// The list refreshes by itself when a drive is plugged in or taken out (6.6).
    private void StartWatching(Action changed)
    {
        if (options.Snapshot != null) return;
        try {
            var w=DeviceInformation.CreateWatcher("System.Devices.InterfaceClassGuid:=\"{53f56307-b6bf-11d0-94f2-00a0c91efb8b}\"",
                null,DeviceInformationKind.DeviceInterface);
            bool ready=false;
            DispatcherQueueTimer? debounce=null;
            void Poke() {
                if (!ready) return;
                DispatcherQueue.TryEnqueue(()=>{
                    debounce ??= DispatcherQueue.CreateTimer();
                    debounce.Interval=TimeSpan.FromSeconds(2);
                    debounce.IsRepeating=false;
                    debounce.Tick+=(_,_)=>{ if (watcher==w) changed(); };
                    debounce.Stop(); debounce.Start();
                });
            }
            w.EnumerationCompleted+=(_,_)=>ready=true;
            w.Added+=(_,_)=>Poke();
            w.Removed+=(_,_)=>Poke();
            watcher=w;
            w.Start();
        } catch { watcher=null; }
    }

    private void RenderDrives(StackPanel host,Phase phase,bool inspect,Button? next)
    {
        var keep=selected;
        selected=null;
        host.Children.Clear();
        var shown=phase.Disks.Where(d=>!d.SystemDisk && (!d.Internal || showInternal)).OrderBy(d=>d.Number).ToList();
        if (shown.Count==0) host.Children.Add(Notice(Texts.NoDrives,false));
        var cards=Stack(8);
        cards.Margin=new(0,0,4,0);
        foreach (var disk in shown) {
            var problem=disk.Problem(inspect ? 0 : built!.Size,showInternal);
            bool can=problem=="" && !inspect;
            var card=new DriveCard(disk,problem,problem!="" ? Texts.Unavailable : inspect ? Texts.Eligible : Texts.Select,can,
                eligibleStatic:inspect && problem=="");
            if (can) {
                card.Checked+=(_,_)=>{ selected=disk; if (next!=null) next.IsEnabled=true; };
                cards.Children.Add(Frame(card));
                if (keep!=null && keep.Number==disk.Number && keep.Fingerprint==disk.Fingerprint) { card.IsChecked=true; }
            } else cards.Children.Add(card);
        }
        if (shown.Count>0) host.Children.Add(cards);
        if (next!=null && selected==null) next.IsEnabled=false;
        host.Children.Add(Voice(Texts.DrivesHidden,18,Muted));
        var tick=Tick(Texts.ShowInternal,out var tickFramed);
        tick.IsChecked=showInternal;
        tick.Checked+=(_,_)=>{ showInternal=true; RenderDrives(host,phase,inspect,next); };
        tick.Unchecked+=(_,_)=>{ showInternal=false; RenderDrives(host,phase,inspect,next); };
        host.Children.Add(tickFramed);
    }

    // ---- 7 Confirm ----

    private CheckBox? confirmBackup; private TextBox? confirmTyped;

    private void ShowConfirm()
    {
        if (selected==null || built==null || selected.Problem(built.Size,showInternal)!="") return;
        StopWatching();
        Page(Step.Confirm);
        var disk=selected;
        var image=built;
        bool allowFixed=showInternal;
        body.Children.Add(Notice(Texts.EraseNotice));
        var who=Stack(4);
        who.Children.Add(Voice(disk.Name,30));
        who.Children.Add(SystemText(Rules.GB(disk.Size)+Texts.Separator+disk.Location,16,Ink,true));
        body.Children.Add(who);
        body.Children.Add(Voice(Texts.OnItNow(disk.Volumes),18,Ink2));
        if (disk.Internal || !disk.Removable) body.Children.Add(Notice(Texts.InternalWarning));
        body.Children.Add(Rule());
        var backup=Tick(Texts.EraseTick,out var backupFramed);
        confirmBackup=backup;
        body.Children.Add(backupFramed);
        var typed=new TextBox { MaxLength=256,IsSpellCheckEnabled=false,IsTextPredictionEnabled=false };
        string prompt=Texts.EraseType(disk.Name,Rules.GB(disk.Size));
        StyleField(typed,prompt,Texts.ExactDriveName);
        confirmTyped=typed;
        var ask=Stack(8);
        ask.Children.Add(Voice(prompt,20));
        ask.Children.Add(Frame(typed));
        ask.Children.Add(Voice(Texts.TypeExactly,18,Muted));
        body.Children.Add(ask);
        body.Children.Add(Voice(Texts.AdminPrompt+" "+Texts.CantCancel,18,Muted));
        ActionButton(Texts.Back,()=>ShowPicker(false),back:true);
        var erase=ActionButton(Texts.EraseAndWrite,()=>{
            if (Rules.CanConfirm(disk,image,backup.IsChecked==true,typed.Text,allowFixed))
                _=ShowWrite(disk,image,backup.IsChecked==true,typed.Text);
        },Kind.Danger);
        erase.IsEnabled=false;
        void Validate()=>erase.IsEnabled=Rules.CanConfirm(disk,image,backup.IsChecked==true,typed.Text,allowFixed);
        typed.TextChanged+=(_,_)=>Validate();
        backup.Checked+=(_,_)=>Validate();
        backup.Unchecked+=(_,_)=>Validate();
    }

    // ---- 8 Write & verify ----

    private Action ActionFor(UserFailure f,Action retry,Action back,Action choose) => f.Action switch {
        ErrorAction.TryAgain or ErrorAction.CheckAgain => retry,
        ErrorAction.ChooseAnother => choose,
        _ => back
    };

    private async Task ShowWrite(UsbDrive drive,BuiltImage image,bool backup,string typed)
    {
        if (writing || !Rules.CanConfirm(drive,image,backup,typed,showInternal)) return;
        writing=true;
        KeepAwake(true);
        Page(Step.Write);
        body.Children.Add(SystemText(drive.Name+Texts.Separator+drive.Location,16,Ink,true));
        var stage=Stack(12);
        var waiting=Stack(8);
        waiting.Children.Add(Voice(Texts.WaitingAdmin,30));
        waiting.Children.Add(Voice(Texts.WaitingAdminBody,20,Ink2));
        stage.Children.Add(waiting);
        body.Children.Add(stage);
        var notice=Notice(Texts.WriteNotice);
        body.Children.Add(notice);
        Announce(Texts.WaitingAdmin);
        var progress=new ActivityPanel(this,Texts.WriteProgress);
        try {
            await bridge.Write(drive,image,backup,typed,progress.OnEvent,showInternal,()=>{
                stage.Children.Clear();
                stage.Children.Add(progress.Panel);
            });
            if (stage.Children.Count==0 || stage.Children[0]!=progress.Panel) { stage.Children.Clear(); stage.Children.Add(progress.Panel); }
            progress.Finish(StepNames.Title("verify"));
            await Task.Delay(options.Snapshot!=null ? 0 : 1000);
            writing=false;
            ShowDone(drive,image);
        }
        catch (Exception e) {
            var f=Failures.From(e,"failed");
            body.Children.Clear();
            body.Children.Add(SystemText(drive.Name+Texts.Separator+drive.Location,16,Ink,true));
            (string, Action)? other = f.Code is "failed" or "" ? ("Choose another USB drive",()=>ShowPicker(false)) : null;
            body.Children.Add(ErrorPanel(f,ActionFor(f,()=>_=ShowWrite(drive,image,backup,typed),ShowAccount,()=>ShowPicker(false)),other));
            if (f.Code is not ("admin" or "drive-gone" or "confirm")) body.Children.Add(Voice(Texts.WriteIncomplete,20));
            footer.Children.Clear();
            writing=false;
        }
        finally { writing=false; KeepAwake(false); }
    }

    // ---- 9 Done ----

    private FrameworkElement? reportHost;
    private string? reportPath;

    private void ShowDone(UsbDrive drive,BuiltImage image)
    {
        Page(Step.Done);
        reportPath=null;
        var head=Stack(8);
        head.Children.Add(Voice(Texts.DoneState(drive.Name),30));
        head.Children.Add(Voice(Texts.DoneSub(user),22,Ink2));
        body.Children.Add(head);
        body.Children.Add(Rule());
        bool storageBad=hardware?.Parts.Any(p=>p.Kind=="storage" && p.Status=="unsupported")==true;
        var steps=image.Instructions.Length>0 ? image.Instructions : Texts.NextSteps(storageBad);
        var list=Stack(8);
        for(int i=0;i<steps.Length;i++) {
            var row=Columns(32,0);
            var number=SystemText((i+1).ToString("00"),16,Muted,true);
            number.Margin=new(0,2,0,0);
            row.Put(number);
            row.Put(Voice(steps[i],20),1);
            AutomationProperties.SetName(row,$"Step {i+1}. {steps[i]}");
            list.Children.Add(row);
        }
        body.Children.Add(list);
        body.Children.Add(Notice(Texts.NotTestedBooting,false));
        var host=Stack(8);
        reportHost=host;
        body.Children.Add(host);
        ShowReportIdle(host,drive,image);
        FooterLink(Texts.InstallationGuide,()=>Open(Repository+"/blob/main/docs/install.md"));
        ActionButton(Texts.Finish,Close,Kind.Primary);
    }

    private void ShowReportIdle(StackPanel host,UsbDrive drive,BuiltImage image) => ReportRow(host,drive,image,null,null);

    /// The Make a report button stays; the saved path and link, or the wait, sit beside it (6.9).
    private void ReportRow(StackPanel host,UsbDrive drive,BuiltImage image,FrameworkElement? beside,FrameworkElement? below)
    {
        host.Children.Clear();
        var row=Stack(16,true);
        var b=Desk.Button(Texts.MakeReport,()=>_=MakeReport(host,drive,image));
        b.IsEnabled=!(beside is TextBlock);
        row.Children.Add(Framed(b,false));
        if (beside!=null) { beside.VerticalAlignment=VerticalAlignment.Center; row.Children.Add(beside); }
        host.Children.Add(row);
        if (below!=null) host.Children.Add(below);
    }

    private async Task MakeReport(StackPanel host,UsbDrive drive,BuiltImage image)
    {
        ReportRow(host,drive,image,Voice(Texts.MakingReport,18,Muted),null);
        Announce(Texts.MakingReport,false);
        try {
            var snapshotOnly=options.Snapshot!=null;
            if (snapshotOnly) await Task.Delay(500);
            if (Reports.Fail) throw new IOException("The Downloads folder is not writable.");
            string path=snapshotOnly ? @"C:\Users\you\Downloads\anathema-report-20261214-021500.zip"
                : await Task.Run(()=>Reports.Save(hardware,image,user));
            reportPath=path;
            var line=Stack(12,true);
            var shown=MonoText(Reports.MiddleTruncate(path,36),Ink2);
            shown.IsTextSelectionEnabled=false;
            shown.VerticalAlignment=VerticalAlignment.Center;
            AutomationProperties.SetName(shown,"Report saved to "+path);
            line.Children.Add(shown);
            line.Children.Add(Linked(Texts.ShowInExplorer,()=>Reports.Reveal(path),out _));
            ReportRow(host,drive,image,line,null);
            Announce("Report saved");
        } catch (Exception e) {
            ReportRow(host,drive,image,null,ErrorPanel(Failures.From(e,"failed"),()=>_=MakeReport(host,drive,image)));
        }
    }
}
