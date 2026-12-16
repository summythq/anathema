using System.Diagnostics;
using System.Text.Json;
using Microsoft.UI.Dispatching;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Automation.Peers;
using Microsoft.UI.Xaml.Controls;
using static Anathema.Desk;

namespace Anathema;

internal sealed partial class InstallerWindow
{
    private static readonly Stopwatch Clock = Stopwatch.StartNew();

    // ---- 2 Check this PC ----

    private void ShowCheck()
    {
        Page(Step.Check);
        hardware=null; space=null; licenseHash=null;
        body.Children.Add(Loading(Texts.ReadingHardware));
        ActionButton(Texts.Back,ShowWelcome,back:true);
        var next=ActionButton(Texts.Next,ShowLicense,Kind.Primary);
        next.IsEnabled=false;
        _=Busy(async token=>{
            var found=await bridge.Run("check",token);
            token.ThrowIfCancellationRequested();
            hardware=found;
            ShowParts(found,next,token);
        },error=>{
            body.Children.Clear();
            if (error is CoreFailure { Incomplete: true }) {
                var none = new UserFailure("",Texts.NoPartsMessage,Texts.NoPartsNext,ErrorAction.TryAgain,"");
                body.Children.Add(ErrorPanel(none,ShowCheck));
                body.Children.Add(Linked(Texts.BuildForAnotherPcLink,()=>{
                    otherPC=true; ShowCheck();
                },out _));
            } else body.Children.Add(ErrorPanel(Failures.From(error,"failed"),ShowCheck));
        });
    }

    private void ShowParts(Phase found,Button next,CancellationToken token)
    {
        body.Children.Clear();
        body.Children.Add(SystemText(found.Board=="" ? Texts.ThisPc : found.Board,16,Ink,true));
        var buildInfo=Stack(8);
        buildInfo.Children.Add(Voice(Bridge.NativeBundle ? Texts.CheckingSpace : Texts.CheckingWsl,20,Muted));
        body.Children.Add(buildInfo);
        var skip=Tick(Texts.BuildForAnotherPc,out var skipFramed);
        skip.IsChecked=otherPC;
        skipTick=skip;
        body.Children.Add(skipFramed);
        var results=Stack(0);
        // Rows that read the same (three HD Audio controllers, two USB hosts) become one row with a count,
        // even when their device ids differ. Details keeps every id.
        foreach (var group in found.Parts.GroupBy(p=>(p.Kind,p.Name,p.Status,p.Detail))) {
            var first = group.First();
            var part = first with { Technical = string.Join("\n", group.Select(p=>p.Technical).Where(t=>t.Length > 0).Distinct()) };
            results.Children.Add(Rule());
            results.Children.Add(PartRow(part,group.Count()));
        }
        body.Children.Add(results);
        var blocked=Stack(0);
        body.Children.Add(blocked);
        bool canContinue=false;
        void Update() {
            otherPC=skip.IsChecked==true;
            bool blocks=found.Parts.Any(p=>p.Blocks);
            next.IsEnabled=canContinue && (otherPC || !blocks);
            blocked.Children.Clear();
            if (blocks && !otherPC) {
                var t=Stack(4);
                t.Children.Add(SystemText(Texts.BlockedTitle,15,Ink,true));
                t.Children.Add(Voice(Texts.BlockedBody,20,Ink2));
                blocked.Children.Add(Notice(t));
            }
        }
        skip.Checked+=(_,_)=>Update();
        skip.Unchecked+=(_,_)=>Update();
        FooterLink(Texts.Rescan,ShowCheck);
        if (found.Issue.StartsWith("https://github.com/summythq/anathema-hwdb/issues/new?",StringComparison.Ordinal))
            FooterLink(Texts.AddMyHardware,()=>_ = HardwareDraft(found));
        Update();
        _=Probe(buildInfo,token,ok=>{ canContinue=ok; Update(); });
    }

    private async Task Probe(StackPanel buildInfo,CancellationToken token,Action<bool> done)
    {
        try {
            var probe=await bridge.Run("probe",token);
            token.ThrowIfCancellationRequested();
            space=probe.Environment!;
            buildInfo.Children.Clear();
            string problem=space.Problem();
            if (space.Native) {
                if (problem.Length==0) buildInfo.Children.Add(Voice(Texts.NativeReady(space.Clang,space.Jobs),20,Ink2));
                else buildInfo.Children.Add(Notice(problem+" "+Texts.StillReviewLicense));
                done(true);
                return;
            }
            string ready=space.Clang>=17 ? $"WSL 2 is ready with Clang {space.Clang}." : "WSL 2 is available.";
            if (problem.Length==0) buildInfo.Children.Add(Voice(ready+" You have room to start the build.",20,Ink2));
            else buildInfo.Children.Add(Notice(problem+" "+Texts.StillReviewLicense));
            done(true);
        }
        catch (OperationCanceledException) { }
        catch (Exception e) {
            buildInfo.Children.Clear();
            if (Bridge.NativeBundle) buildInfo.Children.Add(Notice(Failures.From(e,"native").Message));
            else {
                buildInfo.Children.Add(Notice(Texts.WslUnavailable));
                buildInfo.Children.Add(Linked(Texts.HowToSetUpWsl,()=>Open(Repository+"/blob/main/docs/install.md"),out _));
            }
            done(true);
        }
    }

    private async Task HardwareDraft(Phase found)
    {
        var content=Stack(12);
        content.Children.Add(Voice(Texts.AddHardwareBody,20));
        content.Children.Add(Voice(Texts.AddHardwareNote,18,Muted));
        if (await Dialog(Texts.AddMyHardware,content,(Texts.Cancel,false),(Texts.OpenDraft,true))==1) Open(found.Issue);
    }

    private FrameworkElement PartRow(Part part,int count)
    {
        var row=Columns(104*TextScale,0,102*TextScale);
        row.Margin=new(0,12,0,12);
        var label=SystemText(part.Label,15,Muted,true);
        label.Margin=new(0,4,0,0);
        row.Put(label);
        var text=Stack(4);
        text.Margin=new(0,0,12,0);
        text.Children.Add(Voice(part.Name+(count>1?$"  ×{count}":""),22));
        if (part.Detail!="") text.Children.Add(Voice(part.Detail,18,Ink2));
        if (part.Id!="" || part.Technical!="")
            text.Children.Add(new DetailsBox(()=>(part.Id+"\n"+part.Technical).Trim(),open:options.OpenDetails && part.Kind=="network"));
        row.Put(text,1);
        row.Put(Chip(part.Verdict,part.Status),2);
        AutomationProperties.SetName(row,$"{part.Label}, {part.Name}, {part.Detail}. {Texts.VerdictSpoken(part.Status)}.");
        return row;
    }

    // ---- 3 License ----

    private void ShowLicense()
    {
        Page(Step.License);
        licenseHash=null;
        body.Children.Add(Loading(Texts.LicenseLoading));
        ActionButton(Texts.Back,ShowCheck,back:true);
        var agree=ActionButton(Texts.Agree,ShowAccount); // no ring, never the Return default
        agree.IsEnabled=false;
        _=Busy(async token=>{
            var phase=await bridge.Run("license",token);
            token.ThrowIfCancellationRequested();
            body.Children.Clear();
            var head=Stack(12,true);
            head.Children.Add(SystemText("macOS 27.3",16,Ink,true));
            var id=MonoText("26C62",Muted);
            id.IsTextSelectionEnabled=false;
            id.VerticalAlignment=VerticalAlignment.Center;
            head.Children.Add(id);
            body.Children.Add(head);
            body.Children.Add(Voice(Texts.LicenseLead,22));
            var text=Voice(phase.License,18,Ink2);
            text.IsTextSelectionEnabled=true;
            text.Margin=new(14);
            var terms=new ScrollViewer { Content=text, Height=Math.Clamp(root.ActualHeight-376,160,306),
                VerticalScrollBarVisibility=ScrollBarVisibility.Visible,IsTabStop=true };
            AutomationProperties.SetName(terms,Texts.LicenseBoxName);
            body.Children.Add(Frame(new Border { BorderThickness=new(Px(1)),BorderBrush=Paint(Ink), Child=terms }));
            body.Children.Add(Voice(Texts.LicenseAfter,18,Muted));
            licenseHash=phase.Digest;
            agree.IsEnabled=true;
        },error=>{
            body.Children.Clear();
            body.Children.Add(ErrorPanel(Failures.From(error),ShowLicense));
        });
    }

    // ---- 4 Account ----

    private TextBox? fName; private PasswordBox? fPass, fAgain; private Action? revealAccount;
    private CheckBox? skipTick;

    private void ShowAccount()
    {
        if (licenseHash==null) {ShowLicense();return;}
        Page(Step.Account);
        body.Children.Add(Voice(Texts.AccountTitle,22));
        body.Children.Add(Voice(Texts.AccountSub,20,Ink2));
        var name=new TextBox {Text=user,MaxLength=31};
        fName=name;
        var pass=new PasswordBox {PasswordRevealMode=PasswordRevealMode.Hidden};
        var again=new PasswordBox {PasswordRevealMode=PasswordRevealMode.Hidden};
        fPass=pass; fAgain=again;
        StyleField(name,Texts.UserName,Texts.UserNamePlaceholder);
        StyleField(pass,Texts.Password);
        StyleField(again,Texts.RepeatPassword);
        body.Children.Add(Labelled(Texts.UserName,name));
        var pair=Columns(0,0);
        pair.ColumnSpacing=16;
        pair.Put(Labelled(Texts.Password,pass));
        pair.Put(Labelled(Texts.RepeatPassword,again),1);
        body.Children.Add(pair);
        var validation=SystemText("",15,Red);
        validation.MinHeight=22;
        body.Children.Add(validation);
        body.Children.Add(Rule());
        var spaceInfo=Stack(8);
        body.Children.Add(spaceInfo);
        ActionButton(Texts.Back,()=>{pass.Password=again.Password=""; ShowLicense();},back:true);
        var build=ActionButton(Texts.DownloadAndBuild,()=>{
            if (licenseHash==null || Rules.AccountProblem(name.Text,pass.Password,again.Password)!="" || space?.Problem()!="") return;
            user=name.Text;
            char[] password=pass.Password.ToCharArray();
            pass.Password=again.Password="";
            ShowBuild(password,licenseHash);
        },Kind.Primary);
        build.IsEnabled=false;
        // A problem shows after 600 ms of quiet or when the field is left, never mid-word (6.4).
        var touched=new HashSet<Control>();
        var quiet=new DispatcherTimer {Interval=TimeSpan.FromMilliseconds(600)};
        void Validate(bool reveal) {
            string problem=Rules.AccountProblem(name.Text,pass.Password,again.Password);
            build.IsEnabled=problem=="" && space?.Problem()=="" && licenseHash!=null;
            if (problem=="") {
                validation.Foreground=Paint(Muted);
                validation.Text=Texts.PasswordStays;
            } else {
                validation.Foreground=Paint(Red);
                // Only name the field the person has already worked on.
                bool userBad=Rules.AccountProblem(name.Text,"abcd","abcd")!="";
                bool show=reveal && (userBad ? touched.Contains(name) : touched.Contains(pass) || touched.Contains(again));
                validation.Text=show ? problem : "";
            }
        }
        quiet.Tick+=(_,_)=>{ quiet.Stop(); Validate(true); };
        void Typed(Control c) { touched.Add(c); Validate(false); quiet.Stop(); quiet.Start(); }
        name.TextChanged+=(_,_)=>Typed(name);
        pass.PasswordChanged+=(_,_)=>Typed(pass);
        again.PasswordChanged+=(_,_)=>Typed(again);
        foreach (Control c in new Control[]{name,pass,again}) c.LostFocus+=(_,_)=>{ if (touched.Contains(c)) { quiet.Stop(); Validate(true); } };
        revealAccount=()=>{ touched.Add(name); touched.Add(pass); touched.Add(again); Validate(true); };
        void Refresh() {
            space=null;
            Validate(false);
            spaceInfo.Children.Clear();
            spaceInfo.Children.Add(Voice(Texts.CheckingSpace,20,Muted));
            _=Busy(async token=>{
                var response=await bridge.Run("probe",token);
                token.ThrowIfCancellationRequested();
                space=response.Environment!;
                ShowSpace(spaceInfo);
                Validate(false);
            },e=>{spaceInfo.Children.Clear();spaceInfo.Children.Add(Notice(Failures.From(e,Bridge.NativeBundle ? "native" : "wsl").Message));});
        }
        FooterLink(Texts.CheckSpaceAgain,Refresh);
        Refresh();
    }

    private void ShowSpace(StackPanel spaceInfo)
    {
        spaceInfo.Children.Clear();
        if (space!.Native) {
            if (space.Problem()!="") spaceInfo.Children.Add(Notice(space.Problem()));
            else if (space.LinuxNeed == 0) spaceInfo.Children.Add(Voice(Texts.SpaceNativeReady,18,Ink2));
            else spaceInfo.Children.Add(Voice(Texts.NativeSpace(Rules.GB(space.LinuxNeed+space.WindowsNeed),
                space.VirtualDiskDrive,Rules.GB(space.LinuxFree)),18,Ink2));
            return;
        }
        if (space.Problem()!="") spaceInfo.Children.Add(Notice(space.Problem()));
        else spaceInfo.Children.Add(Voice(Texts.SpaceEnough(Rules.GB(space.WindowsFree),Rules.GB(space.WindowsNeed)),18,Ink2));
        spaceInfo.Children.Add(Voice(space.LinuxNeed == 0 ? Texts.SpaceWslReady
            : Texts.SpaceWsl(Rules.GB(Math.Min(space.LinuxFree,space.VirtualDiskFree ?? long.MaxValue)),Rules.GB(space.LinuxNeed)),18,Ink2));
    }

    // ---- 5 Download & build ----

    private ActivityPanel? activity;
    private FrameworkElement? buildTail;

    private void ShowBuild(char[] password,string accepted)
    {
        Page(Step.Build);
        built=null; selected=null;
        KeepAwake(true);
        var progress=new ActivityPanel(this,Texts.DownloadAndBuildProgress);
        progress.Model.ImageOnly=true;
        activity=progress;
        body.Children.Add(progress.Panel);
        var tail=Stack(12);
        tail.Children.Add(Voice(Texts.BuildKeepAwake,20,Ink2));
        tail.Children.Add(Voice(Texts.BuildBigDownload,18,Muted));
        body.Children.Add(tail);
        buildTail=tail;
        BuildFooter(running:true);
        var stop=cancelButton!;
        void Failed(Exception e) {
            KeepAwake(false);
            footer.Children.Clear(); links.Children.Clear();
            BuildFooter(running:false);
            progress.Failed();
            body.Children.Remove(tail);
            body.Children.Insert(0,ErrorPanel(Failures.From(e,"failed"),ShowAccount));
        }
        void Cancelled() {
            KeepAwake(false);
            progress.Stopped();
            footer.Children.Clear(); links.Children.Clear();
            body.Children.Remove(tail);
            body.Children.Insert(0,Notice(Texts.BuildCancelled,false));
            ActionButton(Texts.BackToAccount,ShowAccount,Kind.Primary);
        }
        _=Busy(async token=>{
            try {
                var env=await bridge.Run("probe",token);
                string problem=env.Environment!.Problem();
                if (problem!="") throw new CoreFailure("space",problem);
                var fetched=await bridge.Run("fetch",token,progress.OnEvent,accepted);
                if (!string.Equals(fetched.Digest,accepted,StringComparison.OrdinalIgnoreCase))
                    throw new CoreFailure("license","The license has changed. Review the new terms first.");
                var result=await bridge.Run("build",token,progress.OnEvent,user,password);
                token.ThrowIfCancellationRequested();
                built=result.Image!;
                progress.Finish(Texts.InstallerReady(built.Size));
                KeepAwake(false);
                body.Children.Remove(tail);
                body.Children.Add(Voice(Texts.BuildNext,20,Ink2));
                footer.Children.Clear(); links.Children.Clear();
                ActionButton(Texts.Back,ShowAccount,back:false);
                ActionButton(Texts.ChooseUsbDrive,()=>ShowPicker(false),Kind.Primary);
            } finally { Array.Clear(password); }
        },Failed,Cancelled);
        stop.Click+=(_,_)=>{stop.IsEnabled=false;stop.Content=Texts.Stopping;};
    }

    private Button? cancelButton;

    /// Cancel on the left, Back and the next step on the right, both off while it runs (6.5).
    private void BuildFooter(bool running)
    {
        cancelButton=null;
        if (running) {
            var cancel=Desk.Button(Texts.Cancel,()=>pending?.Cancel());
            links.Children.Add(Framed(cancel,false));
            cancelButton=cancel;
        }
        var back=ActionButton(Texts.Back,ShowAccount);
        back.IsEnabled=!running;
        if (!running) escButton=null;
        var next=ActionButton(Texts.ChooseUsbDrive,()=>{},Kind.Primary);
        next.IsEnabled=false;
        defaultButton=null;
    }

    /// The state line, bar, progress line, checklist and Details of a build or a write (5.7).
    internal sealed class ActivityPanel
    {
        private readonly InstallerWindow owner;
        internal readonly StackPanel Panel=Stack(12);
        private readonly TextBlock state=Voice(Texts.GettingReady,30);
        private readonly HardBar bar;
        private readonly TextBlock line=SystemText("",15,Muted);
        private readonly StackPanel list=Stack(4);
        private readonly DetailsBox details;
        internal readonly Activity Model=new();
        private int bucket=-1;
        private bool done, failed, stopped;

        internal ActivityPanel(InstallerWindow owner,string barName)
        {
            this.owner=owner;
            bar=new HardBar(barName);
            bar.Set(null);
            var under=Stack(8);
            under.Children.Add(bar);
            under.Children.Add(line);
            details=new DetailsBox(()=>string.Join("\n",Model.Notes),()=>Model.Notes.Count,owner.options.OpenDetails);
            details.Visibility=Visibility.Collapsed;
            Panel.Children.Add(state);
            Panel.Children.Add(under);
            Panel.Children.Add(list);
            Panel.Children.Add(details);
            AutomationProperties.SetLiveSetting(line,AutomationLiveSetting.Polite);
        }

        internal void OnEvent(JsonElement e)
        {
            string kind=e.Text("event");
            Model.Apply(kind,e.Text("id"),e.Text("text"),e.Number("done"),e.Number("total"),e.Text("unit"),Clock.Elapsed.TotalSeconds);
            Redraw(kind=="step");
        }

        internal void Apply(string kind,string id,string text,long doneN,long total,string unit)
        {
            Model.Apply(kind,id,text,doneN,total,unit,Clock.Elapsed.TotalSeconds);
            Redraw(kind=="step");
        }

        internal void Redraw(bool stepChanged=false)
        {
            state.Text=Model.CurrentTitle ?? Texts.GettingReady;
            if (!done) bar.Set(Model.Fraction,failed);
            line.Text=done ? "" : Model.Fraction!=null ? Model.ProgressLine(Clock.Elapsed.TotalSeconds,!failed && !stopped) :
                (Model.CurrentTitle!=null && ReduceMotion ? Texts.Working : "");
            list.Children.Clear();
            foreach (var step in Model.Steps) {
                var row=Stack(8,true);
                row.Children.Add(new Border { Width=8,Height=8,VerticalAlignment=VerticalAlignment.Center,
                    Background=step.Done ? Paint(Ink) : Clear,BorderBrush=Paint(Ink),BorderThickness=new(step.Done ? 0 : 2) });
                row.Children.Add(SystemText(step.Title,15,step.Done ? Muted : Ink));
                AutomationProperties.SetName(row,step.Title+", "+(step.Done ? "done" : failed || stopped ? "stopped" : "in progress"));
                list.Children.Add(row);
            }
            details.Visibility=Model.Notes.Count>0 ? Visibility.Visible : Visibility.Collapsed;
            details.Refresh();
            int now=(int)((Model.Fraction ?? 0)*10);
            if (stepChanged) { bucket=-1; if (Model.CurrentTitle!=null) owner.Announce(Model.CurrentTitle,false); }
            else if (Model.Fraction!=null && now!=bucket) { bucket=now; owner.Announce(now*10+" percent",false); }
        }

        internal void Finish(string text)
        {
            done=true;
            Model.Finish();
            state.Text=text;
            bar.Set(1);
            Redraw();
            state.Text=text;
            line.Text="";
        }

        internal void Failed() { failed=true; bar.Set(Model.Fraction ?? 0,true); Redraw(); }

        /// Cancelled by the person: keep what was reached, drop the time estimate.
        internal void Stopped() { stopped=true; Redraw(); }
    }
}
