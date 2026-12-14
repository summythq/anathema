using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using System.Text.Json;
using static Anathema.Desk;

namespace Anathema;

internal sealed partial class InstallerWindow
{
    private void Loading(string text)
    {
        body.Children.Add(Voice(text,26));
        body.Children.Add(new ProgressBar {IsIndeterminate=true,Foreground=Paint(Ink), Height=6});
    }

    private void ShowCheck()
    {
        Page(Step.Check);
        hardware=null; space=null; licenseHash=null;
        Loading("Reading hardware from Windows…");
        ActionButton("Back",ShowWelcome);
        var next=ActionButton("Next",ShowLicense,true);
        next.IsEnabled=false;
        _=Busy(async token=>{
            var found=await bridge.Run("check",token);
            token.ThrowIfCancellationRequested();
            hardware=found;
            body.Children.Clear();
            var machine=SystemText(found.Board=="" ? "This PC" : found.Board,16,Ink,true);
            body.Children.Add(machine);
            var buildInfo=Stack(6);
            buildInfo.Children.Add(Voice("Checking WSL 2 and free space…",20,Muted));
            body.Children.Add(buildInfo);
            var skip=Tick("I’m building the USB for another PC.");
            skip.IsChecked=otherPC;
            bool canPreview=false;
            void UpdateNext() {
                otherPC=skip.IsChecked==true;
                next.IsEnabled=canPreview && (otherPC || !found.Parts.Any(p=>p.Blocks));
            }
            skip.Checked+=(_,_)=>UpdateNext();
            skip.Unchecked+=(_,_)=>UpdateNext();
            body.Children.Add(skip);
            var results=Stack(0);
            foreach (var group in found.Parts.GroupBy(p=>p)) {
                var part=group.Key;
                results.Children.Add(Rule());
                results.Children.Add(PartRow(part,group.Count()));
            }
            body.Children.Add(results);
            links.Children.Add(Link("Rescan",ShowCheck));
            if (found.Issue.StartsWith("https://github.com/summythq/anathema-hwdb/issues/new?",StringComparison.Ordinal))
                links.Children.Add(Link("Add my hardware",()=>_ = HardwareDraft(found)));
            try {
                var probe=await bridge.Run("probe",token);
                token.ThrowIfCancellationRequested();
                space=probe.Environment!;
                buildInfo.Children.Clear();
                string headline=space.Clang>=17 ? $"WSL 2 is ready with Clang {space.Clang}." : "WSL 2 is available.";
                string problem=space.Problem();
                if (problem.Length==0) buildInfo.Children.Add(Voice(headline+" You have room to start the build.",20,Ink2));
                else buildInfo.Children.Add(Notice(problem+" You can still review the license."));
                canPreview=true;
                UpdateNext();
            }
            catch (OperationCanceledException) { throw; }
            catch (Exception error) {
                buildInfo.Children.Clear();
                buildInfo.Children.Add(Notice("The build needs a working WSL 2 Linux installation. "+error.Message));
            }
        },error=>Retry(error,ShowCheck));
    }

    private async Task HardwareDraft(Phase found)
    {
        var content=Stack(12);
        content.Children.Add(Voice("Open a GitHub issue draft with the board, CPU, device names and PCI IDs shown here. You can edit the draft before posting it publicly.",21));
        content.Children.Add(Voice("GitHub receives the draft text when you open the link. Your account password and disk identifiers stay on this PC.",19,Muted));
        if (await Dialog("Add my hardware",content,"Open draft","Cancel")) Open(found.Issue);
    }

    private FrameworkElement PartRow(Part part,int count)
    {
        var row=Columns(103,0,102);
        row.Margin=new(0,11,0,12);
        var label=SystemText(part.Label,15,Muted,true);
        label.Margin=new(0,4,0,0);
        row.Put(label);
        var text=Stack(3);
        text.Margin=new(0,0,10,0);
        var name=Voice(part.Name+(count>1?$"  ×{count}":""),22);
        text.Children.Add(name);
        if (part.Detail!="") text.Children.Add(Voice(part.Detail,18,Ink2));
        if (part.Id!="" || part.Technical!="")
            ToolTipService.SetToolTip(text,(part.Id+"\n"+part.Technical).Trim());
        row.Put(text,1);
        (uint bg,uint fg)=part.Status switch {
            "supported"=>(0xC6F04Eu,0x141A04u),"unsupported"=>(0x4C070Bu,0xFFDAD6u),
            "partial"=>(Ink,Paper),_=>(Pale,Ink2)
        };
        var badge=new Border {Background=Paint(bg),Padding=new(9,3,9,4),VerticalAlignment=VerticalAlignment.Top,
            HorizontalAlignment=HorizontalAlignment.Right,Child=SystemText(part.Verdict,15,fg,true)};
        row.Put(badge,2);
        return row;
    }

    private void ShowLicense()
    {
        Page(Step.License);
        licenseHash=null;
        Loading("Retrieving the software license from Apple…");
        ActionButton("Back",ShowCheck);
        var agree=ActionButton("Agree",ShowAccount);
        agree.IsEnabled=false;
        _=Busy(async token=>{
            var phase=await bridge.Run("license",token);
            token.ThrowIfCancellationRequested();
            body.Children.Clear();
            body.Children.Add(SystemText("macOS 27.3  /  26C5056a",16,Ink,true));
            body.Children.Add(Voice("Read Apple’s terms before continuing. Choose Agree only if you accept them.",21));
            var text=Voice(phase.License,18,Ink2);
            text.IsTextSelectionEnabled=true;
            text.Margin=new(14);
            var terms=new ScrollViewer { Content=text, Height=Math.Clamp(root.ActualHeight-376,160,306),
                VerticalScrollBarVisibility=ScrollBarVisibility.Visible,IsTabStop=true };
            AutomationProperties.SetName(terms,"Apple software license");
            body.Children.Add(new Border { BorderThickness=new(1),BorderBrush=Paint(Ink), Child=terms });
            body.Children.Add(Voice("The full download starts after you set up your local account.",18,Muted));
            licenseHash=phase.Digest;
            agree.IsEnabled=true;
        },error=>Retry(error,ShowLicense));
    }

    private void ShowAccount()
    {
        if (licenseHash==null) {ShowLicense();return;}
        Page(Step.Account);
        body.Children.Add(Voice("Choose a local login for the installed system. Keep it separate from your Apple Account and use a unique password.",22));
        var name=new TextBox {Text=user,Header="User name",MaxLength=31,PlaceholderText="e.g. alex",FontSize=17};
        var pass=new PasswordBox {Header="Password",PasswordRevealMode=PasswordRevealMode.Hidden,FontSize=17};
        var again=new PasswordBox {Header="Repeat password",PasswordRevealMode=PasswordRevealMode.Hidden,FontSize=17};
        foreach (Control field in new Control[]{name,pass,again}) {
            field.BorderThickness=new(1);
            field.BorderBrush=Paint(Ink);
            field.CornerRadius=new(0);
        }
        var pair=Columns(0,0);
        pair.ColumnSpacing=14;
        pair.Put(pass);
        pair.Put(again,1);
        body.Children.Add(name);
        body.Children.Add(pair);
        var validation=Voice("",19,Muted);
        body.Children.Add(validation);
        body.Children.Add(Rule());
        var spaceInfo=Stack(8);
        body.Children.Add(spaceInfo);
        ActionButton("Back",()=>{pass.Password=again.Password=""; ShowLicense();});
        var build=ActionButton("Download & build",()=>{
            if (licenseHash==null || Rules.AccountProblem(name.Text,pass.Password,again.Password)!="" || space?.Problem()!="") return;
            user=name.Text;
            char[] password=pass.Password.ToCharArray();
            pass.Password=again.Password="";
            ShowBuild(password,licenseHash);
        },true);
        void Validate() {
            string problem=Rules.AccountProblem(name.Text,pass.Password,again.Password);
            build.IsEnabled=problem=="" && space?.Problem()=="" && licenseHash!=null;
            validation.Text=problem=="" ? "Your password goes to the local builder through standard input." : problem;
        }
        name.TextChanged+=(_,_)=>Validate();
        pass.PasswordChanged+=(_,_)=>Validate();
        again.PasswordChanged+=(_,_)=>Validate();
        void Refresh() {
            space=null;
            Validate();
            spaceInfo.Children.Clear();
            spaceInfo.Children.Add(Voice("Checking disk space…",20,Muted));
            _=Busy(async token=>{
                var response=await bridge.Run("probe",token);
                token.ThrowIfCancellationRequested();
                space=response.Environment!;
                spaceInfo.Children.Clear();
                if(space.Problem()!="") spaceInfo.Children.Add(Notice(space.Problem()));
                spaceInfo.Children.Add(Voice("Allow about 90 GB for a full build. The macOS installer comes from Apple and the kernel kit comes from a pinned mirror.",19,Ink2));
                Validate();
            },message=>{spaceInfo.Children.Clear();spaceInfo.Children.Add(Notice(message));});
        }
        links.Children.Add(Link("Check space again",Refresh));
        Refresh();
    }

    private void ShowBuild(char[] password,string accepted)
    {
        Page(Step.Build);
        built=null; selected=null;
        var progress=new Activity();
        body.Children.Add(progress.Panel);
        body.Children.Add(Voice("Keep this PC awake. You can cancel and resume later. Nothing is written to your USB drive during this step.",20,Ink2));
        var stop=ActionButton("Cancel",()=>pending?.Cancel());
        void Stopped(string error) {
            footer.Children.Clear();
            body.Children.Add(Notice(error));
            ActionButton("Back to account",ShowAccount,true);
        }
        _=Busy(async token=>{
            try {
                var env=await bridge.Run("probe",token);
                string problem=env.Environment!.Problem();
                if (problem!="") throw new InvalidOperationException(problem);
                var fetched=await bridge.Run("fetch",token,progress.OnEvent,accepted);
                if (!string.Equals(fetched.Digest,accepted,StringComparison.OrdinalIgnoreCase))
                    throw new InvalidOperationException("The license has changed. Review the new terms first.");
                var result=await bridge.Run("build",token,progress.OnEvent,user,password);
                token.ThrowIfCancellationRequested();
                built=result.Image!;
                progress.Finish($"Image verified  /  {Rules.GB(built.Size)}");
                footer.Children.Clear();
                ActionButton("Choose USB",()=>ShowPicker(false),true);
            } finally { Array.Clear(password); }
        },Stopped,()=>Stopped("Build cancelled. Enter your password again to resume."));
        stop.Click+=(_,_)=>{stop.IsEnabled=false;stop.Content="Stopping…";};
    }

    private sealed class Activity
    {
        internal readonly StackPanel Panel=Stack(14);
        private readonly TextBlock title=Voice("Preparing…",30);
        private readonly TextBlock detail=SystemText("",16,Muted);
        private readonly TextBlock messages=new() {
            FontFamily=Mono, FontSize=12, Foreground=Paint(Paper), TextWrapping=TextWrapping.Wrap, IsTextSelectionEnabled=true
        };
        private readonly ProgressBar bar=new() {Foreground=Paint(Ink),Background=Paint(Pale),Height=8,IsIndeterminate=true};
        private readonly Queue<string> log=new();
        private readonly Border logView;

        internal Activity() {
            Panel.Children.Add(title);
            Panel.Children.Add(bar);
            Panel.Children.Add(detail);
            logView=new Border {Padding=new(14),Background=Paint(0x000000),Child=messages,Visibility=Visibility.Collapsed};
            Panel.Children.Add(logView);
        }

        internal void OnEvent(JsonElement e) {
            switch(e.Text("event")) {
                case "step":
                    title.Text=e.Text("title");
                    bar.IsIndeterminate=true;
                    detail.Text="Working…";
                    break;
                case "progress":
                    long total=e.Number("total"),done=e.Number("done");
                    if (total<=0) return;
                    bar.IsIndeterminate=false;
                    bar.Value=Math.Clamp(100.0*done/total,0,100);
                    detail.Text=e.Text("unit")=="bytes" ? $"{Rules.GB(done)} of {Rules.GB(total)}   /   {bar.Value:0}%" :
                        $"{done:N0} of {total:N0} {e.Text("unit")}";
                    break;
                case "warn" or "log":
                    string line=e.Text("text");
                    if(line.Length>180) line=line[..180]+"…";
                    log.Enqueue(line);
                    if(log.Count>5) log.Dequeue();
                    messages.Text=string.Join('\n',log);
                    logView.Visibility=Visibility.Visible;
                    break;
            }
        }

        internal void Finish(string status) {
            title.Text=status;
            bar.IsIndeterminate=false;
            bar.Value=100;
            detail.Text="Complete";
        }
    }
}
